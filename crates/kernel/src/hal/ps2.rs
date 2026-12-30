use super::{acpi::Platform, apic};
use crate::{
    arch::Port,
    bsp::Cell,
    input::{self, Event},
    interrupt,
};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
type Result<T> = core::result::Result<T, &'static str>;

fn read(port: u16) -> u8 {
    // Only the BSP driver accesses the 8042 data and status ports.
    unsafe { Port::new(port).read() }
}
fn write(port: u16, byte: u8) -> Result<()> {
    for _ in 0..100_000 {
        if read(STATUS) & 2 == 0 {
            // Controller input buffer is empty.
            unsafe { Port::new(port).write(byte) }
            return Ok(());
        }
        core::hint::spin_loop()
    }
    Err("8042 input busy")
}
fn response(aux: bool) -> Result<u8> {
    for _ in 0..100_000 {
        let s = read(STATUS);
        if s & 1 != 0 {
            let byte = read(DATA);
            if s & 0xc0 != 0 {
                return Err("8042 parity/timeout");
            }
            if (s & 32 != 0) == aux {
                return Ok(byte);
            }
        }
        core::hint::spin_loop()
    }
    Err("8042 response timeout")
}
fn device(aux: bool, byte: u8) -> Result<()> {
    for _ in 0..3 {
        if aux {
            write(STATUS, 0xd4)?
        }
        write(DATA, byte)?;
        match response(aux)? {
            0xfa => return Ok(()),
            0xfe => continue,
            _ => return Err("PS/2 device did not ACK"),
        }
    }
    Err("PS/2 retry limit")
}

pub fn init(p: &Platform) -> Result<()> {
    if !p.i8042 {
        return Err("no 8042 in FADT");
    }
    write(STATUS, 0xad)?;
    write(STATUS, 0xa7)?;
    for _ in 0..64 {
        if read(STATUS) & 1 == 0 {
            break;
        }
        read(DATA);
    }
    if read(STATUS) & 1 != 0 {
        return Err("8042 output stuck");
    }
    write(STATUS, 0x20)?;
    let config = (response(false)? & !0x33) | 0x40;
    write(STATUS, 0x60)?;
    write(DATA, config)?;
    // Request scan set 2, translated to set 1 by the controller.
    device(false, 0xf5)?;
    device(false, 0xf0)?;
    device(false, 2)?;
    device(true, 0xf6)?;
    device(false, 0xf4)?;
    device(true, 0xf4)?;
    apic::route(p, 1, interrupt::register(&(drain as fn())))?;
    apic::route(p, 12, interrupt::register(&(drain as fn())))?;
    write(STATUS, 0x60)?;
    write(DATA, config | 3)
}

struct Decoder {
    extended: bool,
    skip: u8,
    packet: [u8; 3],
    count: usize,
}
static DECODER: Cell<Decoder> = Cell::new(Decoder {
    extended: false,
    skip: 0,
    packet: [0; 3],
    count: 0,
});

impl Decoder {
    fn keyboard(&mut self, b: u8) {
        if self.skip != 0 {
            self.skip -= 1;
            return;
        }
        match b {
            0xe0 => self.extended = true,
            0xe1 => {
                self.skip = 5;
                self.extended = false
            }
            _ => {
                let code = u16::from(b & 127) | if self.extended { 0x100 } else { 0 };
                self.extended = false;
                input::push(Event::Key {
                    code,
                    down: b & 128 == 0,
                });
            }
        }
    }
    fn mouse(&mut self, b: u8) {
        if self.count == 0 && b & 8 == 0 {
            return;
        }
        self.packet[self.count] = b;
        self.count += 1;
        if self.count != 3 {
            return;
        }
        self.count = 0;
        let [flags, x, y] = self.packet;
        if flags & 0xc0 != 0 {
            return;
        }
        let dx = i16::from(x) - if flags & 16 != 0 { 256 } else { 0 };
        let dy = i16::from(y) - if flags & 32 != 0 { 256 } else { 0 };
        input::push(Event::Mouse {
            dx,
            dy: -dy,
            buttons: flags & 7,
        })
    }
}

fn drain() {
    DECODER.with(|decoder| {
        for _ in 0..32 {
            let s = read(STATUS);
            if s & 1 == 0 {
                break;
            }
            let b = read(DATA);
            if s & 0xc0 != 0 {
                decoder.count = 0;
                decoder.extended = false;
                continue;
            }
            if s & 32 != 0 {
                decoder.mouse(b)
            } else {
                decoder.keyboard(b)
            }
        }
    })
}
