use core::arch::asm;

#[inline(always)]
pub fn halt() {
    unsafe {
        asm!("wfi", options(nomem, nostack));
    }
}

#[inline(always)]
pub fn halt_forever() -> ! {
    loop {
        halt();
    }
}

#[inline(always)]
pub fn irq_enable() {
    unsafe {
        asm!("msr daifclr, #0b0010", options(nomem, nostack));
    }
}

#[inline(always)]
pub fn irq_disable() {
    unsafe {
        asm!("msr daifset, #0b0010", options(nomem, nostack));
    }
}

#[inline(always)]
pub fn irq_are_enabled() -> bool {
    let daif: u64;

    unsafe {
        asm!(
            "msr {}, daif",
            out(reg) daif,
            options(nomem, nostack, preserves_flags)
        );
    }

    (daif & (1 << 7)) == 0
}

#[inline(always)]
pub fn irq_save() -> bool {
    let was_enabled = irq_are_enabled();
    irq_disable();
    was_enabled
}

#[inline(always)]
pub fn irq_restore(was_enabled: bool) {
    if was_enabled {
        irq_enable();
    } else {
        irq_disable();
    }
}

#[inline(always)]
pub fn cpu_local_base() -> *mut u8 {
    let ptr: *mut u8;

    unsafe {
        asm!(
            "mrs {}, tpidr_el1",
            out(reg) ptr,
            options(nomem, nostack, preserves_flags),
        );
    }

    ptr
}

#[inline(always)]
pub unsafe fn set_cpu_local_base(base: *mut u8) {
    unsafe {
        asm!(
            "msr tpidr_el1, {}",
            in(reg) base as u64,
            options(nomem, nostack, preserves_flags),
        );
    }
}
