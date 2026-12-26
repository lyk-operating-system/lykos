use crate::arch::ioport::{inb, outb};

const PORT: u16 = 0x3F8; // COM1

const DATA: u16 = PORT;
const IER: u16 = PORT + 1;
const FCR: u16 = PORT + 2;
const LCR: u16 = PORT + 3;
const MCR: u16 = PORT + 4;
const LSR: u16 = PORT + 5;

pub fn init() {
    unsafe {
        // Disable UART interrupts.
        outb(IER, 0x00);
        // Enable DLAB to configure baud rate.
        outb(LCR, 0x80);
        // 115200 baud, divisor = 1, assuming 1.8432 MHz clock.
        outb(DATA, 0x01);
        outb(IER, 0x00);
        // 8 bits, no parity, one stop bit; disable DLAB.
        outb(LCR, 0x03);
        // Enable and clear FIFOs, trigger at 14 bytes.
        outb(FCR, 0xC7);
        // Enable DTR, RTS and OUT2.
        outb(MCR, 0x0B);
    }
}

pub fn write_str(s: &str) {
    for &b in s.as_bytes() {
        while !tx_empty() {}

        unsafe {
            outb(PORT, b);
        }
    }
}

#[inline(always)]
fn tx_empty() -> bool {
    (unsafe { inb(PORT + 5) } & 0x20) != 0
}
