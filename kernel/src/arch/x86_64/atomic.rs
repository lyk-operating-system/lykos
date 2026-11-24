use core::arch::asm;

#[inline]
pub unsafe fn percpu_cmpxchg_double(
    offset: usize,
    old1: u64,
    old2: u64,
    new1: u64,
    new2: u64,
) -> bool {
    let success: u8;

    unsafe {
        asm!(
            "mov {tmp}, rbx", // Save rbx into a spare GP register chosen by LLVM.
            "mov rbx, {new1}",
            "cmpxchg16b gs:[{offset}]",
            "setz {success}",
            "mov rbx, {tmp}",

            offset = in(reg) offset,
            new1 = in(reg) new1,
            tmp = out(reg) _,

            inout("rax") old1 => _,
            inout("rdx") old2 => _,
            in("rcx") new2,

            success = lateout(reg_byte) success,
            options(nostack),
        );
    }

    success != 0
}

#[inline]
pub unsafe fn cmpxchg_double(ptr: *mut u128, old1: u64, old2: u64, new1: u64, new2: u64) -> bool {
    let success: u8;

    unsafe {
        asm!(
            "mov {tmp}, rbx", // Save rbx into a spare GP register chosen by LLVM.
            "mov rbx, {new1}",
            "lock cmpxchg16b [{ptr}]",
            "setz {success}",
            "mov rbx, {tmp}",

            ptr = in(reg) ptr,
            new1 = in(reg) new1,
            tmp = out(reg) _,

            inout("rax") old1 => _,
            inout("rdx") old2 => _,
            in("rcx") new2,

            success = lateout(reg_byte) success,
            options(nostack),
        );
    }

    success != 0
}
