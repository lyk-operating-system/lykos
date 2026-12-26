use crate::{
    arch::paging::{free_table, pte::PageTable},
    memory::VirtAddr,
};
use core::{arch::asm, ptr::null_mut, sync::atomic::AtomicU64};

const TLB_FLUSH_THRESHOLD: usize = 32;
const DEFERRED_TABLE_BATCH: usize = 16;

/// Mask for bits [43:0] (virtual address [55:12]) for TLBI operands.
/// Bits [63:44] are RES0/TTL/ASID and must not contain sign-extension bits.
const TLBI_VA_MASK: u64 = (1 << 44) - 1;

pub struct TlbBatch {
    addrs: [VirtAddr; TLB_FLUSH_THRESHOLD],
    addr_count: usize,
    full_flush: bool,
    flush_global: bool,
    deferred_tables: [*mut PageTable; DEFERRED_TABLE_BATCH],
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
            self.flush_inner_shareable();
            // TODO: Shootdown IPI to remote CPUs
            self.addr_count = 0;
            self.full_flush = false;
            self.flush_global = false;
        }

        for i in 0..self.table_count {
            free_table(self.deferred_tables[i]);
        }
        self.table_count = 0;
    }

    fn flush_inner_shareable(&self) {
        unsafe {
            asm!("dsb ishst", options(nostack, preserves_flags));

            if !self.full_flush {
                for &addr in &self.addrs[..self.addr_count] {
                    let operand = ((addr.as_usize() as u64) >> 12) & TLBI_VA_MASK;
                    asm!("tlbi vaae1is, {}", in(reg) operand, options(nostack, preserves_flags));
                }
            } else {
                asm!("tlbi vmalle1is", options(nostack, preserves_flags));
            }

            asm!("dsb ish", "isb", options(nostack, preserves_flags));
        }
    }
}
