mod pte;
mod tlb;

use crate::{
    arch::{
        msr::{self, Msr},
        paging::{
            pte::{PageTable, Pte, PteFlags},
            tlb::TlbBatch,
        },
    },
    memory::{
        GIB, KIB, MIB, PAGE_SIZE, PhysAddr, VirtAddr, VmCache, VmProtection, buddy, hhdm_offset,
        page::{Page, PageKind},
    },
};
use core::{
    arch::asm,
    ptr::null_mut,
    sync::atomic::{AtomicU64, Ordering},
};

const PAGE_4KIB: usize = 4 * KIB;
const PAGE_2MIB: usize = 2 * MIB;
const PAGE_1GIB: usize = 1 * GIB;

static HIGHER_HALF_ENTRIES: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

pub struct Map {
    pml4: *mut PageTable,
    active_cpus: AtomicU64,
    pcid: u16,
}

unsafe impl Send for Map {}

impl Map {
    pub fn new() -> Option<Self> {
        let (pml4, _) = alloc_table(0)?;
        let pml4_ref = unsafe { &*pml4 };

        for i in 0..256 {
            pml4_ref.set(256 + i, Pte(HIGHER_HALF_ENTRIES[i].load(Ordering::Acquire)));
        }

        Some(Self {
            pml4,
            active_cpus: AtomicU64::new(0),
            pcid: 0,
        })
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
                return None;
            }
            offset += size;
        }

        batch.flush(&self.active_cpus);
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
            let mut table = self.pml4;

            for level in (1..=4).rev() {
                let idx = pt_index(curr_v, level);
                path[level - 1] = (table, idx);
                let curr = unsafe { &*table };
                let entry = curr.get(idx);
                let step = level_size(level);

                if !entry.is_present() {
                    offset += (step - (curr_v.as_usize() & (step - 1))).min(remaining);
                    break;
                }
                if level > 1 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 1 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    // Flush before bailing: earlier entries in the range have already changed.
                    let Some(child) = self.split_huge(curr, idx, level, curr_v, &mut batch) else {
                        batch.flush(&self.active_cpus);
                        return None;
                    };
                    table = child;
                    continue;
                }

                curr.set(idx, Pte::EMPTY);
                batch.invalidate(curr_v, !is_user_addr(curr_v));
                self.reclaim_empty(&path, level, curr_v, &mut batch);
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
            let mut table = self.pml4;

            for level in (1..=4).rev() {
                let idx = pt_index(curr_v, level);
                let curr = unsafe { &*table };
                let entry = curr.get(idx);
                let step = level_size(level);

                if !entry.is_present() {
                    offset += (step - (curr_v.as_usize() & (step - 1))).min(remaining);
                    break;
                }
                if level > 1 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 1 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    // Flush before bailing: earlier entries in the range have already changed.
                    let Some(child) = self.split_huge(curr, idx, level, curr_v, &mut batch) else {
                        batch.flush(&self.active_cpus);
                        return None;
                    };
                    table = child;
                    continue;
                }

                let huge = level > 1;
                let preserved = entry.flags() & (PteFlags::ACCESSED | PteFlags::DIRTY);
                let flags = PteFlags::for_leaf(curr_v, prot, cache, huge) | preserved;
                curr.set(idx, Pte::leaf(entry.addr(level), flags));
                batch.invalidate(curr_v, !is_user_addr(curr_v));
                offset += step;
                break;
            }
        }

        batch.flush(&self.active_cpus);
        Some(())
    }

    pub fn translate(&self, vaddr: VirtAddr) -> Option<PhysAddr> {
        let mut table = self.pml4;

        for level in (1..=4).rev() {
            let entry = unsafe { &*table }.get(pt_index(vaddr, level));
            if !entry.is_present() {
                return None;
            }
            if level == 1 || entry.is_huge(level) {
                return Some(PhysAddr(
                    entry.addr(level).as_usize() + (vaddr.as_usize() & (level_size(level) - 1)),
                ));
            }
            table = entry.table_ptr();
        }

        None
    }

    pub fn load_map(&self) {
        let cr3 = virt_to_phys(self.pml4).as_usize() | (self.pcid as usize);
        unsafe { asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags)) };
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
        let huge = level > 1;
        let new_pte = Pte::leaf(paddr, PteFlags::for_leaf(vaddr, prot, cache, huge));
        let table = unsafe { &*leaf_table };
        let old = table.get(idx);

        if !old.is_present() {
            inc_mapcount(leaf_table);
        }

        table.set(idx, new_pte);

        if old.is_present() {
            batch.invalidate(vaddr, !is_user_addr(vaddr));
            if level > 1 && !old.is_huge(level) {
                self.free_subtree(old.table_ptr(), level - 1, vaddr, batch);
            }
        }
        Some(())
    }

    fn walk_or_alloc(
        &mut self,
        vaddr: VirtAddr,
        target_level: usize,
        batch: &mut TlbBatch,
    ) -> Option<*mut PageTable> {
        let dir_flags = PteFlags::for_dir(vaddr);
        let mut table = self.pml4;
        let mut allocated: [Option<(*mut PageTable, usize)>; 4] = [None; 4];

        for level in (target_level + 1..=4).rev() {
            let idx = pt_index(vaddr, level);
            let curr = unsafe { &*table };
            let entry = curr.get(idx);

            if entry.is_present() {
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
            allocated[level - 1] = Some((table, idx));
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

        let base_phys = entry.addr(level).as_usize();
        let child_is_huge = level == 3;
        let mut child_flags = entry.flags();
        if !child_is_huge {
            let has_pat = child_flags.contains(PteFlags::PAT_HUGE);
            child_flags.remove(PteFlags::HUGE | PteFlags::PAT_HUGE);
            if has_pat {
                child_flags.insert(PteFlags::PAT_4K);
            }
        }

        let child = unsafe { &*child_ptr };
        for i in 0..512 {
            child.set(
                i,
                Pte::leaf(PhysAddr(base_phys + i * child_size), child_flags),
            );
        }

        parent.set(idx, Pte::table(child_phys, PteFlags::for_dir(vaddr)));
        let huge_base = VirtAddr(align_down(vaddr.as_usize(), level_size(level)));
        batch.invalidate(huge_base, !is_user_addr(vaddr));
        batch.flush(&self.active_cpus);
        Some(child_ptr)
    }

    fn reclaim_empty(
        &self,
        path: &[(*mut PageTable, usize); 4],
        from_level: usize,
        vaddr: VirtAddr,
        batch: &mut TlbBatch,
    ) {
        let user = is_user_addr(vaddr);
        for level in from_level..4 {
            let (table, _) = path[level - 1];
            if dec_mapcount(table) > 0 || (level == 3 && !user) {
                break;
            }
            let (parent, parent_idx) = path[level];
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
            if !entry.is_present() {
                continue;
            }
            let vaddr = base + i * level_size(level);
            if level > 1 && !entry.is_huge(level) {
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
        for &(parent, idx) in allocated[from_level - 1..4].iter().flatten() {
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
        let pml4 = unsafe { &*self.pml4 };

        for i in 0..256 {
            let entry = pml4.get(i);
            if entry.is_present() {
                self.free_subtree(
                    entry.table_ptr(),
                    3,
                    VirtAddr(i * level_size(4)),
                    &mut batch,
                );
            }
        }

        batch.defer_free(self.pml4, &self.active_cpus);
        batch.flush(&self.active_cpus);
    }
}

/*
 * Global initialization
 */

pub fn init() {
    let flags = PteFlags::PRESENT | PteFlags::WRITE;

    for slot in &HIGHER_HALF_ENTRIES {
        let (_, phys) = alloc_table(0).expect("Could not preallocate higher-half PML3 tables");
        slot.store(Pte::table(phys, flags).0, Ordering::Release);
    }

    init_percpu();
}

pub fn init_percpu() {
    // Setup PAT register.
    // Write-Back | Write-Combining | Device (uncached)
    let pat: u64 = 6 | (1 << 8) | (0 << 16);
    unsafe { msr::write(Msr::Pat, pat) };
}

/*
 * Helpers
 */

fn alloc_table(used_entries: i32) -> Option<(*mut PageTable, PhysAddr)> {
    let page = buddy::alloc(0)?;
    page.set_mapcount(used_entries);
    page.set_kind(PageKind::PageTable);

    let phys = page.get_addr();
    let ptr = phys_to_virt(phys);

    unsafe { core::ptr::write_bytes(ptr as *mut u8, 0, PAGE_SIZE) };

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
        PAGE_4KIB => 1,
        PAGE_2MIB => 2,
        PAGE_1GIB => 3,
        _ => panic!("Invalid page size: {size:#x}"),
    }
}

fn pt_index(vaddr: VirtAddr, level: usize) -> usize {
    (vaddr.as_usize() >> (12 + 9 * (level - 1))) & 0x1FF
}

const fn level_size(level: usize) -> usize {
    1 << (12 + 9 * (level - 1))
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
