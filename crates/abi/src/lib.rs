#![no_std]
// INT 0x80: RAX number, RDI/RSI arguments. Result in RAX, payload in RDX/RCX.
pub const EXIT: u64 = 0;
pub const YIELD: u64 = 1;
pub const PID: u64 = 2;
pub const TIME_NS: u64 = 3;
pub const SEND: u64 = 4;
pub const RECEIVE: u64 = 5;
pub const BUFFER: u64 = 6;
pub const OPEN: u64 = 7;
pub const READ: u64 = 8;
pub const CLOSE: u64 = 9;
pub const WAIT: u64 = 10;
pub const NEXT_INPUT: u64 = 11;
pub const KEYBOARD: &str = "/dev/input/keyboard";
pub const MOUSE: &str = "/dev/input/mouse";
pub const BAD_FD: u64 = u64::MAX - 4;
pub const INVALID: u64 = u64::MAX - 5;
pub const NO_FILE: u64 = u64::MAX - 6;
pub const IDLE_PID: u64 = 0;
pub const INIT_PID: u64 = 1;
pub const DESKTOP: u64 = 10;
pub const DISPLAY: u64 = 12;
pub const PRESENT: u64 = 13;
pub const CLOCK: u64 = 14;
pub const SCANOUT: u64 = 0x4000_0400_0000;
pub const WORK: u64 = 0x4000_0800_0000;
pub const CACHE: u64 = 0x4000_1000_0000;
mod apps;
pub use apps::APPS;
// Window slots are independent of image indices. One slot is reserved
// for the task manager so it remains reachable at maximum capacity.
// There is no window limit: slots are allocated lazily as windows open.
pub const CLIENTS: usize = SLOTS as usize;
pub const IPC_CAPACITY: usize = 16;
pub const ALREADY_RUNNING: u64 = u64::MAX - 7;
pub const fn process_data(bytes: u64, image: usize) -> u64 {
    assert!(bytes <= u32::MAX as u64);
    bytes | ((image as u64) << 32)
}
pub const fn unpack_process(data: u64) -> (u64, usize) {
    (data & 0xffff_ffff, (data >> 32) as usize)
}
pub const NOTES: usize = 0;
pub const CALCULATOR: usize = 1;
pub const PAINT_APP: usize = 2;
pub const TASKMGR: usize = 3;
pub const DESKTOP_SLOT: usize = CLIENTS;
pub const INIT_SLOT: usize = CLIENTS + 1;
pub const IDLE_SLOT: usize = CLIENTS + 2;
pub const PROCESS_SLOTS: usize = CLIENTS + 3;
pub const LAUNCH: u64 = 15;
pub const END_APP: u64 = 16;
pub const PROCESS_INFO: u64 = 17;
pub const START_SESSION: u64 = 18;
pub const SURFACE_PAGES: u64 = 152;
pub const SHARED_BASE: u64 = 0x4000_0020_0000;
pub const SLOT_SIZE: u64 = 0x20_0000;
pub const SLOTS: u64 = u64::MAX;
pub const DENIED: u64 = u64::MAX - 3;

pub const UNKNOWN: u64 = u64::MAX;
pub const NO_PROCESS: u64 = u64::MAX - 1;
pub const AGAIN: u64 = u64::MAX - 2;
