use bitfield_struct::bitfield;

use crate::arch::atomic::{cmpxchg_double, percpu_cmpxchg_double};
use crate::memory::PhysAddr;
use crate::memory::buddy::free;
use crate::memory::page::{Page, PageKind};
use crate::read_once;
use crate::sync::irqguard::IrqGuard;
use crate::sync::spinlock::{RawSpinlock, Spinlock};
use crate::utils::collections::list::{List, ListNode};
use crate::{
    memory::{
        MAX_NUMA_NODES, PAGE_SIZE,
        buddy::{self},
        hhdm_offset,
        page::MAX_PAGE_ORDER,
    },
    percpu::PerCpu,
};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering, compiler_fence};
use core::{
    mem::offset_of,
    ptr::{self, NonNull},
};

pub struct Cache {
    per_cpu: PerCpu<CacheCpu>,

    name: &'static str,
    size: usize,     // Object size with metadata and accounting for alignment.
    obj_size: usize, // Real object size.
    offset: usize,   // Offset to the "next" pointer when the object is freed.
    align: usize,
    flags: usize,

    order: u8,          // Page order to request per slab.
    min_partial: usize, // Minimum partial slabs kept per node.

    ctor: Option<fn(*mut u8)>, // Constructor function.

    nodes: [RawSpinlock<CacheNode>; MAX_NUMA_NODES],
}

unsafe impl Send for Cache {}
unsafe impl Sync for Cache {}

/*
 * The first two fields form the 16-byte cmpxchg16b operand on x86_64.
 * They must be adjacent and 16-byte aligned.
 */
#[repr(C, align(16))]
struct CacheCpu {
    freelist: *mut u8,
    tid: u64,
    active: *mut Slab,
    partial: List<Slab, SLAB_LIST_NODE_OFF>, // Partial slabs temporarily pinned to this CPU.
}

struct CacheNode {
    partial: List<Slab, SLAB_LIST_NODE_OFF>,
}

const MIN_PARTIAL: usize = 5;
const MAX_PARTIAL: usize = 10;

impl Cache {
    pub fn new(
        name: &'static str,
        obj_size: usize,
        align: usize,
        flags: usize,
        ctor: Option<fn(*mut u8)>,
    ) -> Self {
        let ptr_size = size_of::<*mut u8>();
        let ptr_align = align_of::<*mut u8>();

        let align = align.max(ptr_align);
        debug_assert!(align.is_power_of_two());

        let (offset, unaligned_total) = if ctor.is_some() {
            let offset = (obj_size + ptr_align - 1) & !(ptr_align - 1);
            (offset, offset + ptr_size)
        } else {
            (0, obj_size.max(ptr_size))
        };

        let size = (unaligned_total + align - 1) & !(align - 1);

        // Try to fit at least 8 objects per slab.
        let target_slab_size = size * 8;
        let mut order = 0;
        while (PAGE_SIZE << order) < target_slab_size {
            order += 1;
        }
        debug_assert!(order <= MAX_PAGE_ORDER);

        // Keep more partial pages for larger objects to reduce strain on the page allocator.
        let min_partial = (size.ilog2() as usize).clamp(MIN_PARTIAL, MAX_PARTIAL);

        Self {
            per_cpu: PerCpu::new(),
            name,
            size,
            obj_size,
            offset,
            align,
            order,
            flags,
            min_partial,
            ctor,
            nodes: [const { Spinlock::new(CacheNode::new()) }; MAX_NUMA_NODES],
        }
    }

    /// Inlined fastpath.
    #[inline(always)]
    pub fn alloc(&self) -> Option<NonNull<u8>> {
        let freelist_offset = self.per_cpu.offset() + offset_of!(CacheCpu, freelist);

        loop {
            unsafe {
                let cpu_ptr = self.per_cpu.local_ptr();
                let tid = read_once!((*cpu_ptr).tid);
                compiler_fence(Ordering::SeqCst);
                let object = read_once!((*cpu_ptr).freelist);
                let active = read_once!((*cpu_ptr).active);

                if object.is_null() || active.is_null() {
                    return self.slab_alloc();
                }

                let next = self.get_freepointer(object);
                let success = percpu_cmpxchg_double(
                    freelist_offset,
                    object as u64,
                    tid,
                    next as u64,
                    self.next_tid(tid),
                );

                if success {
                    return NonNull::new(object);
                }
            }
        }
    }

    /// Slowpath.
    ///
    /// Interrupts are disabled.
    ///
    /// SLUB's refill order:
    ///   1. Refill from the active slab's shared freelist.
    ///   2. Promote a slab from this CPU's partial list.
    ///   3. Refill active + CPU partial list from the node partial list.
    ///   4. Allocate a brand new slab.
    fn slab_alloc(&self) -> Option<NonNull<u8>> {
        // Steps 1, 2, and 3 share the same window with IRQs disabled.
        {
            let _irq = IrqGuard::new();
            let cpu_ptr = self.per_cpu.local_ptr();

            unsafe {
                // 1. Refill from the active slab's shared freelist.
                let active = (*cpu_ptr).active;
                if !active.is_null() {
                    let fl = self.get_freelist(active);
                    if !fl.is_null() {
                        (*cpu_ptr).freelist = self.get_freepointer(fl);
                        (*cpu_ptr).tid = self.next_tid((*cpu_ptr).tid);
                        return NonNull::new(fl);
                    }

                    // `get_freelist` already unfroze the full slab.
                    (*cpu_ptr).active = ptr::null_mut();
                    (*cpu_ptr).tid = self.next_tid((*cpu_ptr).tid);
                }

                // 2. Promote a slab from this CPU's partial list.
                if let Some(partial_slab) = (*cpu_ptr).partial.pop_front() {
                    let partial_slab_ptr = partial_slab.as_ptr();
                    let fl = self.get_freelist(partial_slab_ptr);
                    debug_assert!(!fl.is_null(), "cpu.partial slab had empty freelist");

                    (*cpu_ptr).active = partial_slab_ptr;
                    (*cpu_ptr).freelist = self.get_freepointer(fl);
                    (*cpu_ptr).tid = self.next_tid((*cpu_ptr).tid);
                    return NonNull::new(fl);
                }

                // 3. Refill active + CPU partial list from the node partial list.
                if let Some((slab_ptr, fl)) = self.get_partial_node(cpu_ptr) {
                    (*cpu_ptr).active = slab_ptr;
                    (*cpu_ptr).freelist = self.get_freepointer(fl);
                    (*cpu_ptr).tid = self.next_tid((*cpu_ptr).tid);
                    return NonNull::new(fl);
                }
            }
        }

        // 4. Allocate a brand new slab.
        let (slab, fl) = Slab::new(self)?;
        let slab_ptr = slab.as_ptr();
        let rest = self.get_freepointer(fl);

        let displaced = {
            let _irq = IrqGuard::new();
            // Reload `cpu_ptr` in case we migrated CPUs while IRQs were enabled.
            let cpu_ptr = self.per_cpu.local_ptr();

            unsafe {
                if (*cpu_ptr).active.is_null() {
                    (*cpu_ptr).active = slab_ptr;
                    (*cpu_ptr).freelist = rest;
                    (*cpu_ptr).tid = self.next_tid((*cpu_ptr).tid);
                    false
                } else {
                    true
                }
            }
        };

        // An IRQ populated `active` while we were in `Slab::new`.
        // Keep `fl` for the caller and return the remaining objects without retrying.
        if displaced {
            self.deactivate_slab(slab_ptr, rest);
        }

        NonNull::new(fl)
    }

    /// Acquires an active slab and refills `cpu.partial` from the node partial list.
    /// NOTE: Must be called with local IRQs disabled.
    #[inline]
    fn get_partial_node(&self, cpu_ptr: *mut CacheCpu) -> Option<(*mut Slab, *mut u8)> {
        let mut node = self.nodes[0].lock(); // TODO: Use to current CPU's NUMA node.

        let active = node.partial.pop_front()?;
        let active_ptr = active.as_ptr();
        let freelist = self.acquire_slab(active_ptr, true);

        for _ in 0..MIN_PARTIAL {
            let Some(partial) = node.partial.pop_front() else {
                break;
            };

            self.acquire_slab(partial.as_ptr(), false);

            unsafe {
                (*cpu_ptr).partial.push_front(partial);
            }
        }

        Some((active_ptr, freelist))
    }

    /// Acquires an active slab and refills `cpu.partial` from the node partial list.
    /// `steal_freelist == true` takes its freelist for `cpu.active` (`inuse = objects`)
    /// otherwise keeps its freelist intact for `cpu.partial`.
    ///
    /// NOTE: Must be called with local IRQs disabled.
    #[inline]
    fn acquire_slab(&self, slab_ptr: *mut Slab, steal_freelist: bool) -> *mut u8 {
        let slab = unsafe { &*slab_ptr };

        loop {
            let old_fl = unsafe { read_once!(slab.freelist) };
            let old_cnt = unsafe { read_once!(slab.counters) };
            debug_assert!(!old_cnt.frozen());
            debug_assert!(!old_fl.is_null());

            let (new_fl, new_cnt) = if steal_freelist {
                (
                    ptr::null_mut(),
                    old_cnt.with_inuse(old_cnt.objects()).with_frozen(true),
                )
            } else {
                (old_fl, old_cnt.with_frozen(true))
            };

            if unsafe { slab.cmpxchg(old_fl, old_cnt, new_fl, new_cnt) } {
                return old_fl;
            }
        }
    }

    /// Unfreezes a slab and returns any remaining CPU-local freelist objects to it.
    /// NOTE: Must be called with local IRQs disabled.
    fn deactivate_slab(&self, slab_ptr: *mut Slab, cpu_freelist: *mut u8) {
        let slab = unsafe { &*slab_ptr };

        let mut free_delta = 0;
        let mut tail = ptr::null_mut();
        let mut iter = cpu_freelist;
        while !iter.is_null() {
            free_delta += 1;
            tail = iter;
            iter = self.get_freepointer(iter);
        }

        // Lockless fastpath: if no objects are being returned and `slab.freelist` is empty,
        // the slab is full and we can unfreeze without using `node.lock()`.
        if cpu_freelist.is_null() {
            loop {
                let old_fl = unsafe { read_once!(slab.freelist) };
                if !old_fl.is_null() {
                    break;
                }
                let old_cnt = unsafe { read_once!(slab.counters) };
                debug_assert!(old_cnt.frozen());
                let new_cnt = old_cnt.with_frozen(false);

                if unsafe { slab.cmpxchg(ptr::null_mut(), old_cnt, ptr::null_mut(), new_cnt) } {
                    return;
                }
            }
        }

        // Partial or empty slab: hold IRQ-safe `node.lock()` across unfreeze so a
        // concurrent remote `kfree` cannot race on `node.partial`.
        let should_free = {
            let _irq = IrqGuard::new();
            let mut node = self.nodes[0].lock(); // TODO: use actual numa node

            let (new_fl, new_inuse) = loop {
                let old_fl = unsafe { read_once!(slab.freelist) };
                let old_cnt = unsafe { read_once!(slab.counters) };
                debug_assert!(old_cnt.frozen());

                let new_inuse = old_cnt.inuse() - free_delta;
                let new_cnt = old_cnt.with_inuse(new_inuse).with_frozen(false);

                let new_fl = if !cpu_freelist.is_null() {
                    self.set_freepointer(tail, old_fl);
                    cpu_freelist
                } else {
                    old_fl
                };

                if unsafe { slab.cmpxchg(old_fl, old_cnt, new_fl, new_cnt) } {
                    break (new_fl, new_inuse);
                }
            };

            if new_inuse == 0 && node.partial.length >= self.min_partial {
                true
            } else {
                if !new_fl.is_null() {
                    node.partial
                        .push_front(unsafe { NonNull::new_unchecked(slab_ptr) });
                }
                false
            }
        };

        if should_free {
            unsafe {
                free(&*Slab::page_ptr(slab_ptr));
            }
        }
    }

    /// Inlined fastpath.
    #[inline(always)]
    pub unsafe fn free(&self, object: NonNull<u8>) {
        let obj_ptr = object.as_ptr();
        let slab_ptr = unsafe { Slab::from_object(obj_ptr) };
        let freelist_offset = self.per_cpu.offset() + offset_of!(CacheCpu, freelist);

        loop {
            unsafe {
                let cpu_ptr = self.per_cpu.local_ptr();
                let tid = read_once!((*cpu_ptr).tid);
                compiler_fence(Ordering::SeqCst);
                let active = read_once!((*cpu_ptr).active);

                if slab_ptr != active {
                    return self.slab_free(slab_ptr, obj_ptr);
                }

                let freelist = read_once!((*cpu_ptr).freelist);
                self.set_freepointer(obj_ptr, freelist);

                let success = percpu_cmpxchg_double(
                    freelist_offset,
                    freelist as u64,
                    tid,
                    obj_ptr as u64,
                    self.next_tid(tid),
                );

                if success {
                    return;
                }
            }
        }
    }

    /// Slowpath.
    ///
    /// SLUB's free order:
    ///   1. Locklessly push to `slab.freelist` if the slab is frozen, or already
    ///      on `node.partial` and will not become empty.
    ///   2. Lock IRQs, acquire `node.lock()` and push to `slab.freelist` to handle
    ///      unfrozen slabs transitioning full->partial or partial->empty.
    ///      (remove from `node.partial` if above `min_partial`).
    ///   3. Return the empty slab to the buddy allocator.
    fn slab_free(&self, slab_ptr: *mut Slab, object: *mut u8) {
        let slab = unsafe { &*slab_ptr };

        // 1.
        loop {
            let old_fl = unsafe { read_once!(slab.freelist) };
            let old_cnt = unsafe { read_once!(slab.counters) };

            let new_inuse = old_cnt.inuse() - 1;
            let was_full = old_fl.is_null();
            let is_empty = new_inuse == 0;

            if !old_cnt.frozen() && (was_full || is_empty) {
                break;
            }

            self.set_freepointer(object, old_fl);
            let new_cnt = old_cnt.with_inuse(new_inuse);

            if unsafe { slab.cmpxchg(old_fl, old_cnt, object, new_cnt) } {
                return;
            }
        }

        // 2.
        let should_free = {
            let _irq = IrqGuard::new();
            let mut node = self.nodes[0].lock(); // TODO: use current NUMA node

            loop {
                let old_fl = unsafe { read_once!(slab.freelist) };
                let old_cnt = unsafe { read_once!(slab.counters) };

                let new_inuse = old_cnt.inuse() - 1;
                let was_full = old_fl.is_null();
                let was_frozen = old_cnt.frozen();

                self.set_freepointer(object, old_fl);
                let new_cnt = old_cnt.with_inuse(new_inuse);

                if unsafe { slab.cmpxchg(old_fl, old_cnt, object, new_cnt) } {
                    if was_frozen {
                        // Another CPU froze it while we waited for `node.lock()`.
                        break false;
                    }

                    if was_full {
                        // Handle 1-object slabs that go straight from full to empty.
                        if new_inuse == 0 && node.partial.length >= self.min_partial {
                            break true;
                        }
                        unsafe {
                            node.partial.push_front(NonNull::new_unchecked(slab_ptr));
                        }
                        break false;
                    }

                    // Previously partial, now empty.
                    if new_inuse == 0 && node.partial.length > self.min_partial {
                        unsafe {
                            node.partial.remove(NonNull::new_unchecked(slab_ptr));
                        }
                        break true;
                    }

                    break false;
                }
            }
        };

        // 3.
        if should_free {
            unsafe {
                free(&*Slab::page_ptr(slab_ptr));
            }
        }
    }

    #[inline]
    fn get_freepointer(&self, object: *mut u8) -> *mut u8 {
        unsafe {
            let ptr = object.add(self.offset) as *const AtomicPtr<u8>;
            (*ptr).load(Ordering::Relaxed)
        }
    }

    #[inline]
    fn set_freepointer(&self, object: *mut u8, next: *mut u8) {
        unsafe { (object.add(self.offset) as *mut *mut u8).write(next) }
    }

    #[inline]
    fn get_freelist(&self, slab_ptr: *mut Slab) -> *mut u8 {
        let slab = unsafe { &*slab_ptr };

        loop {
            let old_fl = unsafe { read_once!(slab.freelist) };
            let old_cnt = unsafe { read_once!(slab.counters) };

            let new_cnt = old_cnt
                .with_inuse(old_cnt.objects())
                .with_frozen(!old_fl.is_null());

            if unsafe { slab.cmpxchg(old_fl, old_cnt, null_mut(), new_cnt) } {
                return old_fl;
            }
        }
    }

    #[inline]
    fn next_tid(&self, tid: u64) -> u64 {
        tid.wrapping_add(1)
    }
}

impl CacheCpu {
    const fn new(cpu_id: usize) -> Self {
        Self {
            freelist: ptr::null_mut(),
            tid: cpu_id as u64,
            active: ptr::null_mut(),
            partial: List::new(),
        }
    }
}

impl CacheNode {
    const fn new() -> Self {
        Self {
            partial: List::new(),
        }
    }
}

#[repr(C)]
pub struct Slab {
    // cmpxchg can be used on freelist and counters at once.
    freelist: *mut u8,
    counters: SlabCounters,
    pub cache: *mut Cache,
    list_node: ListNode,
}

const SLAB_LIST_NODE_OFF: usize = offset_of!(Slab, list_node);

#[bitfield(u64)]
#[derive(PartialEq, Eq)]
struct SlabCounters {
    #[bits(16)]
    inuse: u16,
    #[bits(15)]
    objects: u16,
    #[bits(1)]
    frozen: bool,
    #[bits(32)]
    _pad: u32,
}

const _: () = {
    assert!(core::mem::size_of::<Slab>() <= 64);
};

impl Slab {
    /// Allocates a page from the buddy allocator, initializes the
    /// slab metadata, builds the freelist, and returns
    /// `(slab, initial_freelist)` ready to bind to `CacheCpu`.
    fn new(cache: &Cache) -> Option<(NonNull<Slab>, *mut u8)> {
        let page = buddy::alloc(cache.order)?;
        let memory = (page.get_addr().as_usize() + hhdm_offset()) as *mut u8;

        let obj_cnt = (PAGE_SIZE << cache.order) / cache.size;
        // Initialize the freelist.
        let mut head = ptr::null_mut();
        for i in (0..obj_cnt).rev() {
            let obj = unsafe { memory.add(i * cache.size) };
            if let Some(ctor) = cache.ctor {
                ctor(obj);
            }
            cache.set_freepointer(obj, head);
            head = obj;
        }

        // Write slab metadata into `Page.data`.
        let slab_ptr = unsafe {
            let slot = ptr::addr_of_mut!((*page.data.get()).slab).cast::<Slab>();
            slot.write(Slab {
                freelist: ptr::null_mut(),
                counters: SlabCounters::new()
                    .with_inuse(obj_cnt as u16)
                    .with_objects(obj_cnt as u16)
                    .with_frozen(true),
                cache: cache as *const Cache as *mut Cache,
                list_node: ListNode::default(),
            });

            page.set_kind(PageKind::Slab);
            NonNull::new_unchecked(slot)
        };

        Some((slab_ptr, memory))
    }

    unsafe fn from_object(object: *mut u8) -> *mut Slab {
        let phys = (object as usize) - hhdm_offset();
        let head = Page::from_phys(PhysAddr(phys))
            .expect("Slab object outside physical memory")
            .head();

        debug_assert_eq!(head.kind(), PageKind::Slab);
        unsafe { ptr::addr_of_mut!((*head.data.get()).slab).cast::<Slab>() }
    }

    #[inline]
    unsafe fn cmpxchg(
        &self,
        old_fl: *mut u8,
        old_cnt: SlabCounters,
        new_fl: *mut u8,
        new_cnt: SlabCounters,
    ) -> bool {
        unsafe {
            cmpxchg_double(
                self as *const Slab as *mut u128,
                old_fl as u64,
                old_cnt.into_bits(),
                new_fl as u64,
                new_cnt.into_bits(),
            )
        }
    }

    /// Recover the owning `Page` from a raw `*mut Slab`.
    /// Note: pass a raw pointer derived from `*mut Page` rather than `&Slab`
    /// so pointer provenance covers the full `Page`.
    unsafe fn page_ptr(slab: *mut Slab) -> *mut Page {
        unsafe {
            slab.cast::<u8>()
                .sub(core::mem::offset_of!(Page, data))
                .cast::<Page>()
        }
    }
}
