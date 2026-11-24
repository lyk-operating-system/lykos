/// Performs a volatile read of a place, preventing the compiler from
/// optimizing the read away or reordering it across compiler fences.
/// SAFETY: The caller must ensure the pointer is valid and properly aligned.
#[macro_export]
macro_rules! read_once {
    ($place:expr) => {
        core::ptr::read_volatile(core::ptr::addr_of!($place))
    };
}

/// Performs a volatile write to a place, ensuring the compiler emits the store.
/// SAFETY: The caller must ensure the pointer is valid and properly aligned.
#[macro_export]
macro_rules! write_once {
    ($place:expr, $val:expr) => {
        core::ptr::write_volatile(core::ptr::addr_of_mut!($place), $val)
    };
}
