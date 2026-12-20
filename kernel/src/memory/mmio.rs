#[macro_export]
macro_rules! mmio_read {
    ($addr:expr, $ty:ty) => {
        core::ptr::read_volatile($addr as *const $ty)
    };
}

#[macro_export]
macro_rules! mmio_write {
    ($addr:expr, $value:expr, $ty:ty) => {
        core::ptr::write_volatile($addr as *mut $ty, $value as $ty)
    };
}
