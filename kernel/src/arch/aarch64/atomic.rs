use core::arch::asm;

/// # Safety
/// `offset` must be 16-byte aligned and allocated using `PerCpu`
#[inline]
pub unsafe fn percpu_cmpxchg_double(
    offset: usize,
    old1: u64,
    old2: u64,
    new1: u64,
    new2: u64,
) -> bool {
    let success: u8;

    // TODO: disable preemption!!

    // Armv8.0+ non-LSE
    unsafe {
        asm!(
            "mrs {addr}, tpidr_el1",
            "add {addr}, {addr}, {offset}",
            "2:",
            "ldxp {cur1}, {cur2}, [{addr}]",
            "cmp {cur1}, {old1}",
            "ccmp {cur2}, {old2}, #0, eq",
            "b.ne 3f",
            "stxp {status:w}, {new1}, {new2}, [{addr}]",
            "cbnz {status:w}, 2b",
            "3:",
            "cset {success:w}, eq",

            offset = in(reg) offset,
            old1 = in(reg) old1,
            old2 = in(reg) old2,
            new1 = in(reg) new1,
            new2 = in(reg) new2,
            addr = out(reg) _,
            cur1 = out(reg) _,
            cur2 = out(reg) _,
            status = out(reg) _,

            success = out(reg) success,
            options(nostack),
        );
    }

    success != 0
}

/// # Safety
/// `ptr` must be 16-byte aligned.
#[inline]
pub unsafe fn cmpxchg_double(ptr: *mut u128, old1: u64, old2: u64, new1: u64, new2: u64) -> bool {
    let success: u8;

    // Armv8.0+ non-LSE
    unsafe {
        asm!(
            "2:",
            "ldxp {cur1}, {cur2}, [{ptr}]",
            "cmp {cur1}, {old1}",
            "ccmp {cur2}, {old2}, #0, eq",
            "b.ne 3f",
            "stlxp {status:w}, {new1}, {new2}, [{ptr}]",
            "cbnz {status:w}, 2b",
            "3:",
            "dmb ish", /* full barrier */
            "cset {success:w}, eq",

            ptr = in(reg) ptr,
            old1 = in(reg) old1,
            old2 = in(reg) old2,
            new1 = in(reg) new1,
            new2 = in(reg) new2,
            cur1 = out(reg) _,
            cur2 = out(reg) _,
            status = out(reg) _,

            success = out(reg) success,
            options(nostack),
        );
    }

    success != 0
}
