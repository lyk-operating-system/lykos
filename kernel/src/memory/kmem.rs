use crate::{
    memory::{
        PAGE_SIZE, PhysAddr, buddy, hhdm_offset,
        page::{MAX_PAGE_ORDER, Page, PageKind},
        slub::{Cache, Slab},
    },
    sync::init::LateInit,
};
use core::{
    alloc::Layout,
    ptr::{self, NonNull},
};

const MIN_SHIFT: usize = 3;
const MAX_SLAB_SIZE: usize = 2048;

const CACHE_METADATA: [(usize, &str); 9] = [
    (8, "kmalloc-8"),
    (16, "kmalloc-16"),
    (32, "kmalloc-32"),
    (64, "kmalloc-64"),
    (128, "kmalloc-128"),
    (256, "kmalloc-256"),
    (512, "kmalloc-512"),
    (1024, "kmalloc-1024"),
    (2048, "kmalloc-2048"),
];

static CACHES: LateInit<[Cache; CACHE_METADATA.len()]> = LateInit::uninit();

pub fn kmalloc(layout: Layout) -> Option<NonNull<u8>> {
    if layout.size() == 0 {
        return Some(NonNull::dangling());
    }

    let req = layout.size().max(layout.align());

    if req <= MAX_SLAB_SIZE {
        CACHES[cache_index(req)].alloc()
    } else {
        let pages = req.div_ceil(PAGE_SIZE);
        let order = pages.next_power_of_two().trailing_zeros() as u8;
        if order > MAX_PAGE_ORDER {
            return None;
        }

        let page = buddy::alloc(order)?;
        page.set_kind(PageKind::Kernel);

        let ptr = (page.get_addr().as_usize() + hhdm_offset()) as *mut u8;
        NonNull::new(ptr)
    }
}

pub fn kfree(ptr: NonNull<u8>) {
    let phys = (ptr.as_ptr() as usize - hhdm_offset()) & !(PAGE_SIZE - 1);
    let head = Page::from_phys(PhysAddr(phys))
        .expect("kfree: pointer outside physical memory")
        .head();

    match head.kind() {
        PageKind::Slab => unsafe {
            let slab_ptr = ptr::addr_of_mut!((*head.data.get()).slab).cast::<Slab>();
            let cache = &*(*slab_ptr).cache;
            cache.free(ptr);
        },
        PageKind::Kernel => unsafe {
            buddy::free(head);
        },
        kind => panic!("kfree: unexpected page kind {:?}", kind),
    }
}

pub fn init() {
    let caches = core::array::from_fn(|i| {
        let (size, name) = CACHE_METADATA[i];
        Cache::new(name, size, size, 0, None)
    });

    unsafe {
        CACHES.init(caches);
    }
}

#[inline]
fn cache_index(req_size: usize) -> usize {
    let shift = req_size
        .max(1 << MIN_SHIFT)
        .next_power_of_two()
        .trailing_zeros();
    shift as usize - MIN_SHIFT
}
