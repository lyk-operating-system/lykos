use crate::memory::slub::Slab;
use crate::memory::{PAGE_SIZE, PhysAddr};
use crate::utils::collections::list::ListNode;
use core::cell::UnsafeCell;
use core::mem::{ManuallyDrop, offset_of};
use core::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use core::sync::atomic::{AtomicU32, fence};

pub const MAX_PAGE_ORDER: u8 = 10;

pub(super) struct PageDb {
    pub pages: *mut Page,
    pub page_count: usize,
}

unsafe impl Sync for PageDb {}

pub(super) static mut PAGE_DATABASE: PageDb = PageDb {
    pages: core::ptr::null_mut(),
    page_count: 0,
};

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PageKind {
    Reserved = 0,
    Free = 1,      // Owned by buddy allocator
    Kernel = 2,    // Generic kernel allocation
    Slab = 3,      // Owned by SLUB
    Anon = 4,      // Userspace anonymous memory
    File = 5,      // Page cache
    PageTable = 6, //
    Tail = 7,      // Tail page of a compound (order > 0) allocation
}

#[repr(C)]
pub struct UserPage {
    pub lru: ListNode,
    pub mapping: *mut u8,
    pub index: usize,
    pub private: usize,
}

#[repr(C, align(16))]
pub union PageData {
    pub free_node: ManuallyDrop<ListNode>,
    pub slab: ManuallyDrop<Slab>,
    pub user: ManuallyDrop<UserPage>,
    pub compound_head: *mut Page,
}

#[repr(C, align(64))]
pub struct Page {
    // 16-byte shared header
    pub refcount: AtomicU32,
    pub mapcount: AtomicI32, // PTE mappings; -1 or 0 when unmapped
    pub flags: AtomicU32,
    kind: AtomicU8,
    pub order: AtomicU8, // buddy or compound order
    _pad: [u8; 2],

    // 48-byte type-specific payload
    pub data: UnsafeCell<PageData>,
}

const _: () = {
    assert!(offset_of!(Page, data) == 16);
    assert!(size_of::<Page>() == 64);
};

impl Page {
    #[inline]
    pub fn kind(&self) -> PageKind {
        // SAFETY: only valid PageKind discriminants are ever stored (allegedly /s).
        unsafe { core::mem::transmute(self.kind.load(Ordering::Acquire)) }
    }

    #[inline]
    pub fn set_kind(&self, kind: PageKind) {
        self.kind.store(kind as u8, Ordering::Release);
    }

    pub fn is_free(&self) -> bool {
        self.kind() == PageKind::Free
    }

    /// Resolves a tail page to its head page.
    pub fn head(&self) -> &Page {
        if self.kind() == PageKind::Tail {
            unsafe { &*(*self.data.get()).compound_head }
        } else {
            self
        }
    }

    pub fn get_addr(&self) -> PhysAddr {
        let base = unsafe { PAGE_DATABASE.pages };
        let index = unsafe { (self as *const Page).offset_from_unsigned(base) };
        PhysAddr(index * PAGE_SIZE)
    }

    pub fn from_phys(addr: PhysAddr) -> Option<&'static Page> {
        debug_assert!(addr.is_aligned_to(PAGE_SIZE));
        let idx = addr.as_usize() / PAGE_SIZE;
        unsafe {
            if idx >= PAGE_DATABASE.page_count {
                return None;
            }
            Some(&*PAGE_DATABASE.pages.add(idx))
        }
    }

    pub fn inc_refcount(&self) {
        self.head().refcount.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_refcount(&self) -> bool {
        let head = self.head();
        if head.refcount.fetch_sub(1, Ordering::Release) == 1 {
            fence(Ordering::Acquire);
            true
        } else {
            false
        }
    }

    pub fn set_refcount(&self, count: u32) {
        debug_assert!(self.kind() != PageKind::Tail);
        self.refcount.store(count, Ordering::Relaxed);
    }

    pub fn inc_mapcount(&self) {
        self.mapcount.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_mapcount(&self) -> bool {
        self.mapcount.fetch_sub(1, Ordering::Relaxed) == 1
    }

    pub fn set_mapcount(&self, count: i32) {
        debug_assert!(self.kind() != PageKind::Tail);
        self.mapcount.store(count, Ordering::Relaxed);
    }

    pub fn as_slab(&self) -> Option<&Slab> {
        let head = self.head();
        if head.kind() == PageKind::Slab {
            Some(unsafe { &(*self.data.get()).slab })
        } else {
            None
        }
    }
}
