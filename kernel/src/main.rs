#![no_std]
#![no_main]
#![feature(negative_impls)]
#![feature(offset_of_enum)]
#![feature(stmt_expr_attributes)]

mod arch;
mod boot;
mod logger;
mod memory;
mod panic;
mod percpu;
mod print;
mod sync;
mod sys;
mod utils;

#[unsafe(no_mangle)]
unsafe extern "C" fn kernel_main() -> ! {
    assert!(boot::BASE_REVISION.is_supported());

    arch::init::init_bootstrap_cpu();

    memory::buddy::init();
    memory::vm::init();

    arch::lcpu::halt_forever();
}
