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
    deposit: TableDeposit,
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
            deposit: TableDeposit::new(),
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

    pub fn unmap_range(&mut self, vaddr: VirtAddr, length: usize) {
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
                    offset += (align_down(curr_v.as_usize(), step) + step - curr_v.as_usize())
                        .min(remaining);
                    break;
                }
                if level > 1 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 1 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    table = self.split_huge(curr, idx, level, curr_v, &mut batch);
                    continue;
                }

                curr.set(idx, Pte::EMPTY);
                let release = deposit_for_level(level);
                if release > 0 {
                    self.deposit.release_many(release);
                }
                batch.invalidate(curr_v, !is_user_addr(curr_v));
                self.reclaim_empty(&path, level, curr_v, &mut batch);
                offset += step;
                break;
            }
        }

        batch.flush(&self.active_cpus);
    }

    pub fn protect_range(
        &mut self,
        vaddr: VirtAddr,
        length: usize,
        prot: VmProtection,
        cache: VmCache,
    ) {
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
                    offset += (align_down(curr_v.as_usize(), step) + step - curr_v.as_usize())
                        .min(remaining);
                    break;
                }
                if level > 1 && !entry.is_huge(level) {
                    table = entry.table_ptr();
                    continue;
                }
                if level > 1 && (curr_v.as_usize() % step != 0 || remaining < step) {
                    table = self.split_huge(curr, idx, level, curr_v, &mut batch);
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
        let reserved = deposit_for_level(level);
        if reserved > 0 {
            self.deposit.reserve_many(reserved)?;
        }

        let Some(leaf_table) = self.walk_or_alloc(vaddr, level, batch) else {
            if reserved > 0 {
                self.deposit.release_many(reserved);
            }
            return None;
        };

        let idx = pt_index(vaddr, level);
        let huge = level > 1;
        let new_pte = Pte::leaf(paddr, PteFlags::for_leaf(vaddr, prot, cache, huge));
        let table = unsafe { &*leaf_table };
        let old = table.get(idx);

        if old.is_present() {
            if old.is_huge(level) && reserved > 0 {
                self.deposit.release_many(reserved);
            } else if !old.is_huge(level) && level > 1 {
                self.free_subtree(old.table_ptr(), level - 1, batch);
            }
            batch.invalidate(vaddr, !is_user_addr(vaddr));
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
        let dir_flags = PteFlags::for_dir(vaddr);
        let mut table = self.pml4;
        let mut allocated: [Option<(*mut PageTable, usize)>; 4] = [None; 4];

        for level in (target_level + 1..=4).rev() {
            let idx = pt_index(vaddr, level);
            let curr = unsafe { &*table };
            let entry = curr.get(idx);

            if entry.is_present() {
                table = if entry.is_huge(level) {
                    self.split_huge(curr, idx, level, vaddr, batch)
                } else {
                    entry.table_ptr()
                };
                continue;
            }

            let Some((child_ptr, child_phys)) = alloc_table(0) else {
                self.rollback(&allocated, level + 1, batch);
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
        &mut self,
        parent: &PageTable,
        idx: usize,
        level: usize,
        vaddr: VirtAddr,
        batch: &mut TlbBatch,
    ) -> *mut PageTable {
        let entry = parent.get(idx);
        let child_size = level_size(level - 1);
        let (child_ptr, child_phys) = self.deposit.pop(512);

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
        child_ptr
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

    fn free_subtree(&mut self, table: *mut PageTable, level: usize, batch: &mut TlbBatch) {
        if level > 1 {
            let table_ref = unsafe { &*table };
            for i in 0..512 {
                let entry = table_ref.get(i);
                if !entry.is_present() {
                    continue;
                }
                if entry.is_huge(level) {
                    let release = deposit_for_level(level);
                    if release > 0 {
                        self.deposit.release_many(release);
                    }
                } else {
                    self.free_subtree(entry.table_ptr(), level - 1, batch);
                }
            }
        }
        batch.defer_free(table, &self.active_cpus);
    }

    fn rollback(
        &self,
        allocated: &[Option<(*mut PageTable, usize)>; 4],
        from_level: usize,
        batch: &mut TlbBatch,
    ) {
        for &(parent, idx) in allocated[from_level - 1..4].iter().flatten() {
            let parent_ref = unsafe { &*parent };
            let child = parent_ref.get(idx).table_ptr();
            parent_ref.set(idx, Pte::EMPTY);
            dec_mapcount(parent);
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
                self.free_subtree(entry.table_ptr(), 3, &mut batch);
            }
        }

        batch.defer_free(self.pml4, &self.active_cpus);
        batch.flush(&self.active_cpus);
    }
}

/*
 * TableDeposit
 */

/// Pool of pre-allocated 4 KiB page tables reserved for splitting huge pages,
/// ensuring that page-table allocation cannot fail during the operation.
pub struct TableDeposit {
    head: *mut PageTable,
}

impl TableDeposit {
    pub const fn new() -> Self {
        Self { head: null_mut() }
    }

    pub fn reserve_many(&mut self, count: usize) -> Option<()> {
        for i in 0..count {
            let Some((ptr, _)) = alloc_table(0) else {
                self.release_many(i);
                return None;
            };
            unsafe { *(ptr as *mut *mut PageTable) = self.head };
            self.head = ptr;
        }
        Some(())
    }

    pub fn pop(&mut self, used_entries: i32) -> (*mut PageTable, PhysAddr) {
        assert!(
            !self.head.is_null(),
            "TableDeposit underflow: missing pre-allocated table"
        );

        let ptr = self.head;
        unsafe {
            self.head = *(ptr as *mut *mut PageTable);
            (*ptr).set(0, Pte::EMPTY);
        }

        let phys = virt_to_phys(ptr);
        Page::from_phys(phys).unwrap().set_mapcount(used_entries);
        (ptr, phys)
    }

    pub fn release_one(&mut self) {
        let (ptr, _) = self.pop(0);
        free_table(ptr);
    }

    pub fn release_many(&mut self, count: usize) {
        for _ in 0..count {
            self.release_one();
        }
    }
}

impl Drop for TableDeposit {
    fn drop(&mut self) {
        while !self.head.is_null() {
            self.release_one();
        }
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
    buddy::free(Page::from_phys(virt_to_phys(table)).unwrap());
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

const fn deposit_for_level(level: usize) -> usize {
    match level {
        2 => 1,
        3 => 513,
        _ => 0,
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
