#![no_std]
#![no_main]
#![feature(offset_of_enum)]

mod arch;
mod boot;
mod logger;
mod memory;
mod panic;
mod percpu;
mod print;
mod sync;
mod sys;

#[unsafe(no_mangle)]
unsafe extern "C" fn kernel_main() -> ! {
    assert!(boot::BASE_REVISION.is_supported());

    arch::init::init_bootstrap_cpu();

    memory::buddy::init();
    memory::vm::init();

    arch::lcpu::halt_forever();
}
