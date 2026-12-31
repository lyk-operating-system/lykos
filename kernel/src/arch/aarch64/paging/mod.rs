mod pte;
mod tlb;

use crate::{
    arch::paging::{
        pte::{PageTable, Pte, PteFlags},
        tlb::TlbBatch,
    },
    memory::{
        GIB, KIB, MIB, PAGE_SIZE, PhysAddr, VirtAddr, VmCache, VmProtection, buddy, hhdm_offset,
        page::{Page, PageKind},
    },
};
use core::{arch::asm, ptr::null_mut, sync::atomic::AtomicU64};

const PAGE_4KIB: usize = 4 * KIB;
const PAGE_2MIB: usize = 2 * MIB;
const PAGE_1GIB: usize = 1 * GIB;

static mut HIGHER_HALF_ROOT: *mut PageTable = null_mut();
static mut TTBR1_LOADED: bool = false;

pub struct Map {
    /// `[0]` = TTBR0 (user space),
    /// `[1]` = TTBR1 (shared kernel space)
    ttbr: [*mut PageTable; 2],
    active_cpus: AtomicU64,
    asid: u16,
}

unsafe impl Send for Map {}

impl Map {
    pub fn new() -> Option<Self> {
        let (ttbr0, _) = alloc_table(0)?;
        let ttbr1 = unsafe { HIGHER_HALF_ROOT };
        debug_assert!(!ttbr1.is_null(), "paging::init() not called");

        Some(Self {
            ttbr: [ttbr0, ttbr1],
            active_cpus: AtomicU64::new(0),
            asid: 0,
        })
    }

    #[inline]
    fn root_for(&self, vaddr: VirtAddr) -> *mut PageTable {
        self.ttbr[usize::from(!is_user_addr(vaddr))]
    }

    pub fn map(
        &mut self,
        vaddr: VirtAddr,
        paddr: PhysAddr,
        size: usize,
        prot: VmProtection,
        cache: VmCache,
    ) -> Option<()> {
        let mut batch = TlbBatch::new();
        let res = self.map_one(vaddr, paddr, size, prot, cache, &mut batch);
        batch.flush(&self.active_cpus);
        sync_tables();
        res
    }

    pub fn map_range(
        &mut self,
        vaddr: VirtAddr,
        paddr: PhysAddr,
        length: usize,
        prot: VmProtection,
        cache: VmCache,
    ) -> Option<()> {
        debug_assert!(
            vaddr.as_usize() % PAGE_SIZE == 0
                && paddr.as_usize() % PAGE_SIZE == 0
                && length % PAGE_SIZE == 0
        );

        let mut batch = TlbBatch::new();
        let mut offset = 0;

        while offset < length {
            let curr_v = vaddr + offset;
            let curr_p = paddr + offset;
            let remaining = length - offset;

            let size = [PAGE_1GIB, PAGE_2MIB, PAGE_4KIB]
                .into_iter()
                .find(|&ps| {
                    remaining >= ps && curr_v.as_usize() % ps == 0 && curr_p.as_usize() % ps == 0
                })
                .expect("No valid page size");

            if self
                .map_one(curr_v, curr_p, size, prot, cache, &mut batch)
                .is_none()
            {
                batch.flush(&self.active_cpus);
                sync_tables();
                return None;
            }
            offset += size;
        }

        batch.flush(&self.active_cpus);
        sync_tables();
        Some(())
    }

    #[must_use]
    pub fn unmap_range(&mut self, vaddr: VirtAddr, length: usize) -> Option<()> {
        debug_assert!(vaddr.as_usize() % PAGE_SIZE == 0 && length % PAGE_SIZE == 0);

        let mut batch = TlbBatch::new();
        let mut offset = 0;

        while offset < length {
            let curr_v = vaddr + offset;
            let remaining = length - offset;
            let mut path = [(null_mut(), 0usize); 4];
            let mut table = self.root_for(curr_v);

            // Levels: 3 = root (512 GiB), 2 = 1 GiB, 1 = 2 MiB, 0 = 4 KiB
            for level in (0..=3).rev() {
                let idx = pt_index(curr_v, level);
                path[level] = (table, idx);
                let curr = unsafe { &*table };
                let entry = curr.get(idx);
                let step = level_size(level);

                if !entry.is_valid() {
                    offset += (step - (curr_v.as_usize() & (step - 1))).min(remaining);
                    break;
                }
                if level > 0 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 0 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    let Some(child) = self.split_huge(curr, idx, level, curr_v, &mut batch) else {
                        batch.flush(&self.active_cpus);
                        return None;
                    };
                    table = child;
                    continue;
                }

                curr.set(idx, Pte::EMPTY);
                batch.invalidate(curr_v, !is_user_addr(curr_v));
                self.reclaim_empty(&path, level, &mut batch);
                offset += step;
                break;
            }
        }

        batch.flush(&self.active_cpus);
        Some(())
    }

    #[must_use]
    pub fn protect_range(
        &mut self,
        vaddr: VirtAddr,
        length: usize,
        prot: VmProtection,
        cache: VmCache,
    ) -> Option<()> {
        debug_assert!(vaddr.as_usize() % PAGE_SIZE == 0 && length % PAGE_SIZE == 0);

        let mut batch = TlbBatch::new();
        let mut offset = 0;

        while offset < length {
            let curr_v = vaddr + offset;
            let remaining = length - offset;
            let mut table = self.root_for(curr_v);

            for level in (0..=3).rev() {
                let idx = pt_index(curr_v, level);
                let curr = unsafe { &*table };
                let entry = curr.get(idx);
                let step = level_size(level);

                if !entry.is_valid() {
                    offset += (step - (curr_v.as_usize() & (step - 1))).min(remaining);
                    break;
                }
                if level > 0 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 0 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    let Some(child) = self.split_huge(curr, idx, level, curr_v, &mut batch) else {
                        batch.flush(&self.active_cpus);
                        return None;
                    };
                    table = child;
                    continue;
                }

                let flags = PteFlags::for_leaf(curr_v, prot, cache, level > 0);
                curr.set(idx, Pte::leaf(entry.addr(), flags));
                batch.invalidate(curr_v, !is_user_addr(curr_v));
                offset += step;
                break;
            }
        }

        batch.flush(&self.active_cpus);
        Some(())
    }

    pub fn translate(&self, vaddr: VirtAddr) -> Option<PhysAddr> {
        let mut table = self.root_for(vaddr);

        for level in (0..=3).rev() {
            let entry = unsafe { &*table }.get(pt_index(vaddr, level));
            if !entry.is_valid() {
                return None;
            }
            if level == 0 || entry.is_huge(level) {
                return Some(PhysAddr(
                    entry.addr().as_usize() + (vaddr.as_usize() & (level_size(level) - 1)),
                ));
            }
            table = entry.table_ptr();
        }

        None
    }

    pub fn load_map(&self) {
        // ASID sits in bits [63:48].
        let ttbr0 = virt_to_phys(self.ttbr[0]).as_usize() | ((self.asid as usize) << 48);
        unsafe {
            asm!(
                "msr ttbr0_el1, {0}",
                "isb",
                in(reg) ttbr0,
                options(nostack, preserves_flags)
            );

            // The kernel's higher half map only needs to be loaded once.
            if !TTBR1_LOADED {
                asm!(
                    "msr ttbr1_el1, {0}",
                    "isb",
                    "tlbi vmalle1",
                    "dsb nsh",
                    "isb",
                    in(reg) virt_to_phys(self.ttbr[1]).as_usize(),
                    options(nostack, preserves_flags)
                );
                TTBR1_LOADED = true;
            }
        }
    }

    fn map_one(
        &mut self,
        vaddr: VirtAddr,
        paddr: PhysAddr,
        size: usize,
        prot: VmProtection,
        cache: VmCache,
        batch: &mut TlbBatch,
    ) -> Option<()> {
        debug_assert!(vaddr.as_usize() % size == 0 && paddr.as_usize() % size == 0);

        let level = size_to_level(size);
        let leaf_table = self.walk_or_alloc(vaddr, level, batch)?;

        let idx = pt_index(vaddr, level);
        let huge = level > 0;
        let new_pte = Pte::leaf(paddr, PteFlags::for_leaf(vaddr, prot, cache, huge));
        let table = unsafe { &*leaf_table };
        let old = table.get(idx);

        if old.is_valid() {
            // "break-before-make" clear old entry and invalidate before writing new mapping.
            table.set(idx, Pte::EMPTY);
            batch.invalidate(vaddr, !is_user_addr(vaddr));
            if level > 0 && !old.is_huge(level) {
                self.free_subtree(old.table_ptr(), level - 1, vaddr, batch);
            }
            batch.flush(&self.active_cpus);
        } else {
            inc_mapcount(leaf_table);
        }

        table.set(idx, new_pte);
        Some(())
    }

    fn walk_or_alloc(
        &mut self,
        vaddr: VirtAddr,
        target_level: usize,
        batch: &mut TlbBatch,
    ) -> Option<*mut PageTable> {
        let dir_flags = PteFlags::for_dir();
        let mut table = self.root_for(vaddr);
        let mut allocated: [Option<(*mut PageTable, usize)>; 4] = [None; 4];

        for level in (target_level + 1..=3).rev() {
            let idx = pt_index(vaddr, level);
            let curr = unsafe { &*table };
            let entry = curr.get(idx);

            if entry.is_valid() {
                table = if entry.is_huge(level) {
                    self.split_huge(curr, idx, level, vaddr, batch)?
                } else {
                    entry.table_ptr()
                };
                continue;
            }

            let Some((child_ptr, child_phys)) = alloc_table(0) else {
                self.rollback(&allocated, level + 1, vaddr, batch);
                return None;
            };

            curr.set(idx, Pte::table(child_phys, dir_flags));
            inc_mapcount(table);
            allocated[level] = Some((table, idx));
            table = child_ptr;
        }

        Some(table)
    }

    fn split_huge(
        &self,
        parent: &PageTable,
        idx: usize,
        level: usize,
        vaddr: VirtAddr,
        batch: &mut TlbBatch,
    ) -> Option<*mut PageTable> {
        let entry = parent.get(idx);
        let child_size = level_size(level - 1);
        let (child_ptr, child_phys) = alloc_table(512)?;

        let base_phys = entry.addr().as_usize();
        // level 2 splits into level 1 blocks so its still huge.
        // level 1 splits into level 0 pages so it requires PAGE bit to be set.
        let mut child_flags = entry.flags();
        if level == 1 {
            child_flags.insert(PteFlags::PAGE_4K);
        }

        let child = unsafe { &*child_ptr };
        for i in 0..512 {
            child.set(
                i,
                Pte::leaf(PhysAddr(base_phys + i * child_size), child_flags),
            );
        }

        // "break-before-make" when replacing a Block with a Table:
        let huge_base = VirtAddr(align_down(vaddr.as_usize(), level_size(level)));
        parent.set(idx, Pte::EMPTY);
        batch.invalidate(huge_base, !is_user_addr(vaddr));
        batch.flush(&self.active_cpus);

        parent.set(idx, Pte::table(child_phys, PteFlags::for_dir()));
        sync_tables();
        Some(child_ptr)
    }

    fn reclaim_empty(
        &self,
        path: &[(*mut PageTable, usize); 4],
        from_level: usize,
        batch: &mut TlbBatch,
    ) {
        // Stop before level 3 (the root TTBR0/TTBR1 table).
        for level in from_level..3 {
            let (table, _) = path[level];
            if dec_mapcount(table) > 0 {
                break;
            }
            let (parent, parent_idx) = path[level + 1];
            unsafe { &*parent }.set(parent_idx, Pte::EMPTY);
            batch.defer_free(table, &self.active_cpus);
        }
    }

    fn free_subtree(
        &self,
        table: *mut PageTable,
        level: usize,
        base: VirtAddr,
        batch: &mut TlbBatch,
    ) {
        let table_ref = unsafe { &*table };
        for i in 0..512 {
            let entry = table_ref.get(i);
            if !entry.is_valid() {
                continue;
            }
            let vaddr = base + i * level_size(level);
            if level > 0 && !entry.is_huge(level) {
                self.free_subtree(entry.table_ptr(), level - 1, vaddr, batch);
            } else {
                batch.invalidate(vaddr, !is_user_addr(vaddr));
            }
        }
        batch.defer_free(table, &self.active_cpus);
    }

    fn rollback(
        &self,
        allocated: &[Option<(*mut PageTable, usize)>; 4],
        from_level: usize,
        vaddr: VirtAddr,
        batch: &mut TlbBatch,
    ) {
        for &(parent, idx) in allocated[from_level..4].iter().flatten() {
            let parent_ref = unsafe { &*parent };
            let child = parent_ref.get(idx).table_ptr();
            parent_ref.set(idx, Pte::EMPTY);
            dec_mapcount(parent);
            batch.invalidate(vaddr, !is_user_addr(vaddr));
            batch.defer_free(child, &self.active_cpus);
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        let mut batch = TlbBatch::new();
        let ttbr0 = unsafe { &*self.ttbr[0] };

        // Only free TTBR0 (user space).
        for i in 0..512 {
            let entry = ttbr0.get(i);
            if entry.is_valid() {
                let base = VirtAddr(i * level_size(3));
                self.free_subtree(entry.table_ptr(), 2, base, &mut batch);
            }
        }

        batch.defer_free(self.ttbr[0], &self.active_cpus);
        batch.flush(&self.active_cpus);
    }
}

/*
 * Global initialization
 */

pub fn init() {
    let (ttbr1, _) = alloc_table(0).expect("Could not allocate TTBR1 root table");
    unsafe { HIGHER_HALF_ROOT = ttbr1 };

    init_percpu();
}

pub fn init_percpu() {
    // Setup MAIR_EL1 register.
    let mair: u64 =
        // Write-Back (Normal, I/O WB, R/W-Alloc)
        0b1111_1111
        // Write-Combining (Normal, I/O Non-Cacheable)
        | (0b0100_0100 << 8)
        // Device (Device-nGnRnE)
        | (0b0000_0000 << 16);

    unsafe {
        asm!(
            "msr mair_el1, {mair}",
            "isb",
            mair = in(reg) mair,
            options(nostack, preserves_flags),
        );
    }
}

/*
 * Helpers
 */

fn sync_tables() {
    unsafe { asm!("dsb ishst", "isb", options(nostack, preserves_flags)) };
}

fn alloc_table(used_entries: i32) -> Option<(*mut PageTable, PhysAddr)> {
    let page = buddy::alloc(0)?;
    page.set_mapcount(used_entries);
    page.set_kind(PageKind::PageTable);

    let phys = page.get_addr();
    let ptr = phys_to_virt(phys);

    unsafe { core::ptr::write_bytes(ptr as *mut u8, 0, PAGE_SIZE) };
    sync_tables();

    Some((ptr, phys))
}

fn free_table(table: *mut PageTable) {
    unsafe {
        buddy::free(Page::from_phys(virt_to_phys(table)).unwrap());
    }
}

fn inc_mapcount(table: *const PageTable) {
    Page::from_phys(virt_to_phys(table)).unwrap().inc_mapcount();
}

fn dec_mapcount(table: *const PageTable) -> i32 {
    Page::from_phys(virt_to_phys(table)).unwrap().dec_mapcount()
}

fn size_to_level(size: usize) -> usize {
    match size {
        PAGE_4KIB => 0,
        PAGE_2MIB => 1,
        PAGE_1GIB => 2,
        _ => panic!("Invalid page size: {size:#x}"),
    }
}

fn pt_index(vaddr: VirtAddr, level: usize) -> usize {
    (vaddr.as_usize() >> (12 + 9 * level)) & 0x1FF
}

const fn level_size(level: usize) -> usize {
    1 << (12 + 9 * level)
}

fn is_user_addr(vaddr: VirtAddr) -> bool {
    vaddr.as_usize() < hhdm_offset()
}

const fn align_down(addr: usize, align: usize) -> usize {
    addr & !(align - 1)
}

fn phys_to_virt(phys: PhysAddr) -> *mut PageTable {
    (phys.as_usize() + hhdm_offset()) as *mut PageTable
}

fn virt_to_phys(table: *const PageTable) -> PhysAddr {
    PhysAddr(table as usize - hhdm_offset())
}
