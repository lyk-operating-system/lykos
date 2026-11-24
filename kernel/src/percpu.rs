use core::{
    marker::PhantomData,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::{arch::lcpu::cpu_local_base, memory::PAGE_SIZE, sys::cpu::Cpu};

static NEXT_OFFSET: AtomicUsize = AtomicUsize::new(size_of::<Cpu>());

pub struct PerCpu<T> {
    offset: usize,
    _phantom: PhantomData<T>,
}

unsafe impl<T> Sync for PerCpu<T> {}

impl<T> PerCpu<T> {
    pub fn new() -> Self {
        let size = size_of::<T>();
        debug_assert!(size > 0);
        let align = align_of::<T>();

        let offset = NEXT_OFFSET
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |val| {
                let aligned = (val + align - 1) & !(align - 1);
                let next = aligned + size;

                if next > PAGE_SIZE { None } else { Some(next) }
            })
            .expect("Out of per-CPU memory!");

        let offset = (offset + align - 1) & !(align - 1);

        Self {
            offset,
            _phantom: PhantomData,
        }
    }

    #[inline]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Returns a raw pointer to the current CPU's local data.
    /// # Safety
    /// Safe to call with preemption enabled if only used with atomic/cmpxchg ops
    /// or after verifying CPU residency.
    #[inline]
    pub fn local_ptr(&self) -> *mut T {
        let base = cpu_local_base();
        unsafe { base.add(self.offset).cast::<T>() }
    }

    /// Returns a mutable reference to the current CPU's local data.
    /// # Safety
    /// Interrupts and preemption MUST be disabled, and no other reference
    /// to this `PerCpu<T>` instance on the current CPU may exist.
    #[inline]
    pub unsafe fn local_mut(&self) -> &mut T {
        let base = cpu_local_base();
        unsafe { &mut *base.add(self.offset).cast::<T>() }
    }
}
