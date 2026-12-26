use crate::{
    arch::paging::{is_user_addr, phys_to_virt},
    memory::{PhysAddr, VirtAddr, VmCache, VmProtection},
};
use bitflags::bitflags;
use core::sync::atomic::{AtomicU64, Ordering};

const PTE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
/// Clears bit 12 (huge PAT).
const PTE_HUGE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_E000;

bitflags! {
    /// On x86_64 PAT, PCD, PWT are repurposed as index bits into PAT.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct PteFlags: u64 {
        const PRESENT  = 1 << 0;
        const WRITE    = 1 << 1;
        const USER     = 1 << 2;
        const PWT      = 1 << 3;
        const PCD      = 1 << 4;
        const ACCESSED = 1 << 5;
        const DIRTY    = 1 << 6;
        const HUGE     = 1 << 7;
        const PAT_4K   = 1 << 7;
        const GLOBAL   = 1 << 8;
        const PAT_HUGE = 1 << 12;
        const NX       = 1 << 63;
    }
}

impl PteFlags {
    pub fn for_dir(vaddr: VirtAddr) -> Self {
        let mut flags = Self::PRESENT | Self::WRITE;
        if is_user_addr(vaddr) {
            flags |= Self::USER;
        }
        flags
    }

    pub fn for_leaf(vaddr: VirtAddr, prot: VmProtection, cache: VmCache, huge: bool) -> Self {
        assert!(
            prot.contains(VmProtection::READ),
            "No-read mapping unsupported on x86_64"
        );

        let mut flags = Self::PRESENT;
        if prot.contains(VmProtection::WRITE) {
            flags |= Self::WRITE;
        }
        if !prot.contains(VmProtection::EXECUTE) {
            flags |= Self::NX;
        }
        if is_user_addr(vaddr) {
            flags |= Self::USER;
        } else {
            flags |= Self::GLOBAL;
        }
        if huge {
            flags |= Self::HUGE;
        }
        flags |= match cache {
            VmCache::WriteBack => Self::empty(),
            VmCache::WriteCombining => Self::PWT,
            VmCache::Device => Self::PCD,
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
        let mask = if flags.contains(PteFlags::HUGE) {
            PTE_HUGE_ADDR_MASK
        } else {
            PTE_ADDR_MASK
        };
        Self(((phys.as_usize() as u64) & mask) | flags.bits())
    }

    pub fn is_present(self) -> bool {
        self.flags().contains(PteFlags::PRESENT)
    }

    pub fn is_huge(self, level: usize) -> bool {
        level > 1 && self.flags().contains(PteFlags::HUGE)
    }

    pub fn flags(self) -> PteFlags {
        PteFlags::from_bits_truncate(self.0)
    }

    pub fn addr(self, level: usize) -> PhysAddr {
        let mask = if self.is_huge(level) {
            PTE_HUGE_ADDR_MASK
        } else {
            PTE_ADDR_MASK
        };
        PhysAddr((self.0 & mask) as usize)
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
