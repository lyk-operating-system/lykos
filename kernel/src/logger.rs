use core::fmt::{self, Write};

use crate::{arch::serial, console::Console, sync::spinlock::Spinlock};

const BUFFER_SIZE: usize = 16 * 1024;

pub struct Logger {
    buffer: [u8; BUFFER_SIZE],
    position: usize,
    console: Option<Console>,
}

pub static LOGGER: Spinlock<Logger> = Spinlock::new(Logger {
    buffer: [0; BUFFER_SIZE],
    position: 0,
    console: None,
});

impl Logger {
    pub fn set_console(&mut self, console: Console) {
        self.console = Some(console);
    }
}

impl Write for Logger {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // Some characters use multiple bytes. Don't cut them in half.
        let mut len = s.len().min(BUFFER_SIZE - self.position);
        while !s.is_char_boundary(len) {
            len -= 1;
        }

        // Buffer
        self.buffer[self.position..self.position + len].copy_from_slice(&s.as_bytes()[..len]);
        self.position += len;
        // Serial
        serial::write_str(s);
        // Console
        if let Some(console) = self.console.as_mut() {
            console.write_str(s);
        }

        Ok(())
    }
}
