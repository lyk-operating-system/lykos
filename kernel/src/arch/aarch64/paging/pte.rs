use core::sync::atomic::{AtomicU64, Ordering};

use bitflags::bitflags;

use crate::{
    arch::paging::{is_user_addr, phys_to_virt},
    memory::{PhysAddr, VirtAddr, VmCache, VmProtection},
};

const PTE_ADDR_MASK: u64 = 0x0000_FFFF_FFFF_F000;

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct PteFlags: u64 {
        const VALID      = 1 << 0;
        const TABLE      = 1 << 1;
        const PAGE_4K    = 1 << 1;

        const ATTR_MASK  = 0b111 << 2;
        // Must match MAIR_EL1 setup.
        const ATTR_WB     = 0 << 2;
        const ATTR_WC     = 1 << 2;
        const ATTR_DEVICE = 2 << 2;

        const USER       = 1 << 6;
        const READONLY   = 1 << 7;

        const SH_MASK    = 0b11 << 8;
        const SH_OUTER   = 0b10 << 8;
        const SH_INNER   = 0b11 << 8;

        const ACCESS     = 1 << 10;
        const NG         = 1 << 11;
        const DBM        = 1 << 51;
        const CONTIGUOUS = 1 << 52;
        const PXN        = 1 << 53;
        const UXN        = 1 << 54;
    }
}

impl PteFlags {
    pub fn for_dir() -> Self {
        Self::VALID | Self::TABLE
    }

    pub fn for_leaf(vaddr: VirtAddr, prot: VmProtection, cache: VmCache, huge: bool) -> Self {
        assert!(
            prot.contains(VmProtection::READ),
            "No-read mapping unsupported on aarch64"
        );

        let mut flags = Self::VALID | Self::ACCESS;
        if !huge {
            flags |= Self::PAGE_4K;
        }
        if !prot.contains(VmProtection::WRITE) {
            flags |= Self::READONLY;
        }
        if is_user_addr(vaddr) {
            flags |= Self::USER | Self::NG | Self::PXN;
            if !prot.contains(VmProtection::EXECUTE) {
                flags |= Self::UXN;
            }
        } else {
            flags |= Self::UXN;
            if !prot.contains(VmProtection::EXECUTE) {
                flags |= Self::PXN;
            }
        }
        flags |= match cache {
            VmCache::WriteBack => Self::ATTR_WB | Self::SH_INNER,
            VmCache::WriteCombining => Self::ATTR_WC | Self::SH_OUTER,
            VmCache::Device => Self::ATTR_DEVICE | Self::SH_OUTER,
        };
        flags
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Pte(pub u64);

impl Pte {
    pub const EMPTY: Self = Self(0);

    pub fn table(phys: PhysAddr, flags: PteFlags) -> Self {
        Self((phys.as_usize() as u64 & PTE_ADDR_MASK) | flags.bits())
    }

    pub fn leaf(phys: PhysAddr, flags: PteFlags) -> Self {
        Self((phys.as_usize() as u64 & PTE_ADDR_MASK) | flags.bits())
    }

    pub fn is_valid(&self) -> bool {
        self.flags().contains(PteFlags::VALID)
    }

    pub fn is_huge(self, level: usize) -> bool {
        // Table descriptors L1 and L2 without TABLE (bit 1) are a block.
        level > 0 && !self.flags().contains(PteFlags::TABLE)
    }

    pub fn flags(&self) -> PteFlags {
        PteFlags::from_bits_truncate(self.0 & !PTE_ADDR_MASK)
    }

    pub fn addr(&self) -> PhysAddr {
        PhysAddr((self.0 & PTE_ADDR_MASK) as usize)
    }

    pub fn table_ptr(self) -> *mut PageTable {
        phys_to_virt(PhysAddr((self.0 & PTE_ADDR_MASK) as usize))
    }
}

#[repr(C, align(4096))]
pub struct PageTable {
    entries: [AtomicU64; 512],
}

impl PageTable {
    pub fn get(&self, idx: usize) -> Pte {
        Pte(self.entries[idx].load(Ordering::Acquire))
    }

    pub fn set(&self, idx: usize, pte: Pte) {
        self.entries[idx].store(pte.0, Ordering::Release);
    }
}
