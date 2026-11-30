use crate::{
    arch::paging::{free_table, pte::PageTable},
    memory::VirtAddr,
};
use core::{arch::asm, ptr::null_mut, sync::atomic::AtomicU64};

const TLB_FLUSH_THRESHOLD: usize = 32;
const DEFERRED_TABLE_BATCH: usize = 16;

pub struct TlbBatch {
    addrs: [VirtAddr; TLB_FLUSH_THRESHOLD],
    addr_count: usize,
    full_flush: bool, // `true` if individual invalidations should be replaced with a full flush.
    flush_global: bool, // `true` if global TLB entries must also be invalidated.
    deferred_tables: [*mut PageTable; DEFERRED_TABLE_BATCH], // Stores page tables waiting to be freed.
    table_count: usize,
}

impl TlbBatch {
    pub fn new() -> Self {
        Self {
            addrs: [VirtAddr(0); TLB_FLUSH_THRESHOLD],
            addr_count: 0,
            full_flush: false,
            flush_global: false,
            deferred_tables: [null_mut(); DEFERRED_TABLE_BATCH],
            table_count: 0,
        }
    }

    pub fn invalidate(&mut self, vaddr: VirtAddr, global: bool) {
        self.flush_global |= global;

        if self.full_flush {
            return;
        }

        if self.addr_count < TLB_FLUSH_THRESHOLD {
            self.addrs[self.addr_count] = vaddr;
            self.addr_count += 1;
        } else {
            self.full_flush = true;
        }
    }

    pub fn defer_free(&mut self, table: *mut PageTable, active_cpus: &AtomicU64) {
        if self.table_count == DEFERRED_TABLE_BATCH {
            self.flush(active_cpus);
        }

        self.deferred_tables[self.table_count] = table;
        self.table_count += 1;
    }

    pub fn flush(&mut self, _active_cpus: &AtomicU64) {
        if self.addr_count > 0 || self.full_flush {
            self.flush_local();
            // TODO: Shootdown IPI to remote CPUs in `active_cpus` (or all if `flush_global`).
            self.addr_count = 0;
            self.full_flush = false;
            self.flush_global = false;
        }

        for i in 0..self.table_count {
            free_table(self.deferred_tables[i]);
        }
        self.table_count = 0;
    }

    pub fn flush_local(&self) {
        if !self.full_flush {
            for &addr in &self.addrs[..self.addr_count] {
                unsafe {
                    asm!("invlpg [{}]", in(reg) addr.as_usize(), options(nostack, preserves_flags))
                };
            }
            return;
        }

        unsafe {
            if self.flush_global {
                // Disabling PGE and re-enabling it invalidates global TLB.
                let cr4: u64;
                asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags));
                asm!("mov cr4, {}", in(reg) cr4 & !(1 << 7), options(nostack, preserves_flags));
                asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
            } else {
                // Reloading CR3 invalidates non-global TLB entries.
                let cr3: u64;
                asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags));
                asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
            }
        }
    }
}
