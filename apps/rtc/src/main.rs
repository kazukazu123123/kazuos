#![no_main]
#![no_std]
extern crate alloc;
use alloc::vec::Vec;
use kazuos_abi::*;
use kazuos_runtime::{
    call, exit, kdm_claim, kdm_port_read, kdm_port_write, kdm_register_device, kdm_serve_device,
};

// The first catalog KDM driver: claim the CMOS RTC ports and
// publish /dev/rtc. Reading it returns an HH:MM:SS line, and
// RTC_IOCTL_TIME returns seconds since midnight plus the packed
// date. The kernel starts it with the session; it has no window.
fn cmos(reg: u64) -> u64 {
    // Keep the NMI-disable bit set while indexing, as firmware
    // leaves it; the value comes back on the data port.
    kdm_port_write(0x70, 1, 0x80 | reg).unwrap();
    kdm_port_read(0x71, 1).unwrap()
}
fn decode(value: u64, binary: bool) -> u64 {
    if binary {
        value
    } else {
        (value >> 4) * 10 + (value & 0xf)
    }
}
// Seconds, minutes, hours, day, month, year. Waits out an update
// cycle so the fields belong to one instant.
fn now() -> [u64; 6] {
    for _ in 0..100 {
        if cmos(0x0a) & 0x80 == 0 {
            break;
        }
        call(YIELD, 0, 0);
    }
    let status_b = cmos(0x0b);
    let binary = status_b & 0x04 != 0;
    let hour24 = status_b & 0x02 != 0;
    let raw_hour = cmos(0x04);
    let mut hour = decode(raw_hour & 0x7f, binary);
    if !hour24 {
        // 12-hour mode: the high bit is PM.
        hour = hour % 12 + if raw_hour & 0x80 != 0 { 12 } else { 0 };
    }
    [
        decode(cmos(0x00), binary),
        decode(cmos(0x02), binary),
        hour,
        decode(cmos(0x07), binary),
        decode(cmos(0x08), binary),
        2000 + decode(cmos(0x09), binary),
    ]
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_id: u64) -> ! {
    if kdm_claim(KDM_PORTS, 0x70, 2).is_err() {
        exit(1);
    }
    let Ok(fd) = kdm_register_device("rtc") else {
        exit(1);
    };
    kdm_serve_device(fd, |request| {
        let [second, minute, hour, day, month, year] = now();
        match request.op {
            KDM_OP_READ => {
                let text = alloc::format!("{hour:02}:{minute:02}:{second:02}\n");
                let count = text.len().min(request.arg as usize);
                (count as u64, text.into_bytes())
            }
            KDM_OP_IOCTL if request.arg == RTC_IOCTL_TIME => {
                let mut data = Vec::with_capacity(16);
                data.extend_from_slice(&(hour * 3600 + minute * 60 + second).to_le_bytes());
                data.extend_from_slice(&((year << 32) | (month << 16) | day).to_le_bytes());
                (0, data)
            }
            KDM_OP_WRITE => (READ_ONLY, Vec::new()),
            KDM_OP_CLOSE => (0, Vec::new()),
            _ => (INVALID, Vec::new()),
        }
    })
}
