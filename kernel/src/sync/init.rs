use core::{cell::UnsafeCell, mem::MaybeUninit, ops::Deref};

pub struct LateInit<T>(UnsafeCell<MaybeUninit<T>>);

unsafe impl<T: Send + Sync> Sync for LateInit<T> {}

impl<T> LateInit<T> {
    pub const fn uninit() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    pub unsafe fn init(&self, val: T) -> &T {
        unsafe {
            let inner = &mut *self.0.get();
            inner.write(val);
            inner.assume_init_ref()
        }
    }
}

impl<T> Deref for LateInit<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        unsafe { (*self.0.get()).assume_init_ref() }
    }
}
