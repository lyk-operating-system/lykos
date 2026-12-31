#![no_std]
#![no_main]
#![feature(negative_impls)]
#![feature(stmt_expr_attributes)]
#![allow(dead_code)]

mod arch;
mod boot;
mod console;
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
    arch::serial::init();

    assert!(boot::BASE_REVISION.is_supported());
    console::init();

    println!(
        "{} v{} ({}) # {}\r\n",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        env!("TARGET_ARCH"),
        env!("BUILD_TIMESTAMP"),
    );

    arch::init::init_bootstrap_cpu();

    memory::buddy::init();
    memory::kmem::init();
    memory::vm::init();

    arch::lcpu::halt_forever();
}
