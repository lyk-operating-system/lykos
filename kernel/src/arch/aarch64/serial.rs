use crate::{memory::hhdm_offset, mmio_read, mmio_write};

const UART0: usize = 0x0900_0000;

const DR: usize = 0x00;
const FR: usize = 0x18;
const IBRD: usize = 0x24;
const FBRD: usize = 0x28;
const LCR_H: usize = 0x2C;
const CR: usize = 0x30;

const FR_TXFF: u32 = 1 << 5;

pub fn init() {
    let hhdm = hhdm_offset();
    let va = hhdm + UART0;

    // TODO: stop doing this cheap fix and find a better way (some early paging?)
    // we could also move this code in drivers/ somehow
    // tldr: these registers want nGnRnE memory
    let ttbr1: u64;
    let mair: u64;
    unsafe {
        core::arch::asm!(
            "mrs {0}, ttbr1_el1",
            "mrs {1}, mair_el1",
            out(reg) ttbr1,
            out(reg) mair,
        );
    }
    let dev_idx = (0..8u64)
        .find(|&i| ((mair >> (i * 8)) & 0xff) == 0x00)
        .expect("no Device-nGnRnE slot in MAIR_EL1");
    let l0_phys = (ttbr1 & 0x0000_ffff_ffff_f000) as usize;
    let l0 = (l0_phys + hhdm) as *const u64;
    let l0_entry = unsafe { *l0.add((va >> 39) & 0x1ff) };
    let l1_phys = (l0_entry & 0x0000_ffff_ffff_f000) as usize;
    let l1 = (l1_phys + hhdm) as *mut u64;
    let l1_idx = (va >> 30) & 0x1ff;
    let desc: u64 = 0b01 | (dev_idx << 2) | (1 << 10) | (1 << 53) | (1 << 54);
    unsafe {
        l1.add(l1_idx).write_volatile(desc);
        core::arch::asm!("dsb ishst", "isb");
    }

    // Disable UART.
    write_reg(CR, 0);
    // 115200 baud, assuming a 24 MHz UART clock.
    write_reg(IBRD, 13);
    write_reg(FBRD, 1);
    // 8 bits, no parity, one stop bit, FIFO enabled.
    write_reg(LCR_H, 0x70);
    // Enable UART, transmitter and receiver.
    write_reg(CR, (1 << 0) | (1 << 8) | (1 << 9));
}

pub fn write_str(s: &str) {
    for &b in s.as_bytes() {
        while !tx_empty() {}

        write_reg(DR, b as u32);
    }
}

#[inline(always)]
fn tx_empty() -> bool {
    (read_reg(FR) & FR_TXFF) == 0
}

#[inline(always)]
fn read_reg(offset: usize) -> u32 {
    unsafe { mmio_read!(UART0 + offset + hhdm_offset(), u32) }
}

#[inline(always)]
fn write_reg(offset: usize, value: u32) {
    unsafe {
        mmio_write!(UART0 + offset + hhdm_offset(), value, u32);
    }
}
