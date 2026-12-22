use crate::{boot, logger::LOGGER};

static FONT_DATA: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/font.psf"));

#[derive(Clone, Copy)]
pub struct Font {
    pub width: usize,
    pub height: usize,
    pub glyph_size: usize,
    pub glyphs: &'static [u8],
}

impl Font {
    pub fn new(data: &'static [u8]) -> Option<Self> {
        match data {
            // PSF1
            [0x36, 0x04, _mode, size, ..] if *size > 0 => Some(Font {
                width: 8,
                height: *size as usize,
                glyph_size: *size as usize,
                glyphs: &data[4..],
            }),
            // PSF2
            [0x72, 0xb5, 0x4a, 0x86, ..] if data.len() >= 32 => Some(Font {
                width: read_u32(data, 28),
                height: read_u32(data, 24),
                glyph_size: read_u32(data, 20),
                glyphs: data.get(read_u32(data, 8)..)?,
            }),
            _ => None,
        }
    }
}

fn read_u32(data: &[u8], off: usize) -> usize {
    u32::from_le_bytes(data[off..off + 4].try_into().unwrap()) as usize
}

pub struct Console {
    addr: *mut u8,
    width: usize,
    height: usize,
    pitch: usize,
    col: usize,
    row: usize,
    font: Font,
}

unsafe impl Send for Console {}

impl Console {
    pub unsafe fn new(addr: *mut u8, width: usize, height: usize, pitch: usize) -> Option<Self> {
        let mut console = Self {
            addr,
            width,
            height,
            pitch,
            col: 0,
            row: 0,
            font: Font::new(FONT_DATA)?,
        };
        console.clear_row();
        Some(console)
    }

    pub fn write_char(&mut self, c: char) {
        match c {
            '\n' => return self.newline(),
            '\r' => {
                self.col = 0;
                return;
            }
            _ => {}
        }
        if self.col == self.width / self.font.width {
            self.newline();
        }

        let c = if c.is_ascii() { c } else { '?' };
        let font = self.font;
        let glyph = &font.glyphs[c as usize * font.glyph_size..][..font.glyph_size];

        let bytes_per_row = (font.width + 7) / 8;
        let x0 = self.col * font.width;
        let y0 = self.row * font.height;

        for (dy, row) in glyph.chunks(bytes_per_row).enumerate() {
            for dx in 0..font.width {
                if row[dx / 8] & (0x80 >> (dx % 8)) != 0 {
                    unsafe {
                        self.put_pixel(x0 + dx, y0 + dy, 0x00FF_FFFF);
                    }
                }
            }
        }
        self.col += 1;
    }

    pub fn write_str(&mut self, s: &str) {
        for c in s.chars() {
            self.write_char(c);
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        self.row = (self.row + 1) % (self.height / self.font.height);
        self.clear_row();
    }

    fn clear_row(&mut self) {
        let y0 = self.row * self.font.height;
        for dy in 0..self.font.height {
            for dx in 0..self.width {
                unsafe {
                    self.put_pixel(dx, y0 + dy, 0x0000_0000);
                }
            }
        }
    }

    unsafe fn put_pixel(&mut self, x: usize, y: usize, color: u32) {
        unsafe {
            self.addr
                .add(y * self.pitch + x * 4)
                .cast::<u32>()
                .write_volatile(color);
        }
    }
}

pub fn init() {
    let Some(fb) = boot::FRAMEBUFFER_REQUEST
        .get_response()
        .and_then(|response| response.framebuffers().next())
    else {
        return;
    };
    if fb.bpp() != 32 {
        return;
    }

    let console = unsafe {
        Console::new(
            fb.addr(),
            fb.width() as usize,
            fb.height() as usize,
            fb.pitch() as usize,
        )
    };
    if let Some(console) = console {
        LOGGER.lock().set_console(console);
    }
}
