#![no_std]
// INT 0x80: RAX number, RDI/RSI arguments. Result in RAX, payload in RDX/RCX.
pub const EXIT: u64 = 0;
pub const YIELD: u64 = 1;
pub const GET_PID: u64 = 2;
pub const MONOTONIC_NS: u64 = 3;
pub const IPC_SEND: u64 = 4;
pub const IPC_RECEIVE: u64 = 5;
pub const SURFACE_INFO: u64 = 6;
pub const DEVICE_OPEN: u64 = 7;
pub const DEVICE_READ: u64 = 8;
pub const DEVICE_CLOSE: u64 = 9;
pub const WAIT_EVENT: u64 = 10;
pub const INPUT_NEXT_FD: u64 = 11;
pub const KEYBOARD: &str = "/dev/input/keyboard";
pub const MOUSE: &str = "/dev/input/mouse";
pub const BAD_FD: u64 = u64::MAX - 4;
pub const INVALID: u64 = u64::MAX - 5;
pub const NO_FILE: u64 = u64::MAX - 6;
pub const IDLE_PID: u64 = 0;
pub const INIT_PID: u64 = 1;
pub const DESKTOP: u64 = 10;
pub const DISPLAY_MODE: u64 = 12;
pub const DISPLAY_PRESENT: u64 = 13;
pub const BOOT_CLOCK: u64 = 14;
pub const SCANOUT: u64 = 0x4000_2000_0000;
pub const WORK: u64 = 0x4000_2400_0000;
pub const CACHE: u64 = 0x4000_2800_0000;
mod apps;
pub use apps::APPS;
// Surface slots are address-space resources, independent of image indices
// and window identity. A slot is allocated when a window opens and freed
// when it closes, so the number of windows over time is unbounded. The
// concurrent bound comes from the user address layout below: each surface
// takes one 2 MiB stride in the shared region and one in the snapshot
// cache region, and physical memory (608 KiB of surface plus the same
// again for the snapshot) is exhausted long before the layout is.
pub const SURFACE_SLOTS: usize = 192;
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
// Image indices for processes that are not launchable applications. These
// share the image field of GET_PROCESS_INFO results, not the surface slots.
pub const DESKTOP_IMAGE: usize = 4;
pub const INIT_IMAGE: usize = 5;
pub const IDLE_IMAGE: usize = 6;
pub const APP_LAUNCH: u64 = 15;
pub const APP_TERMINATE: u64 = 16;
pub const GET_PROCESS_INFO: u64 = 17;
pub const START_SESSION: u64 = 18;
pub const LOG_WRITE: u64 = 19;
pub const MEM_ALLOC: u64 = 20;
pub const MEM_FREE: u64 = 21;
pub const SURFACE_PAGES: u64 = 152;
pub const SHARED_BASE: u64 = 0x4000_0020_0000;
pub const SLOT_SIZE: u64 = 0x20_0000;
// Dynamic heap region in the layout gap between the shared surface slots
// and the compositor scanout. MEM_ALLOC maps private RW+NX pages here and
// MEM_FREE unmaps them. The region is 126 MiB of address space per
// process, so physical memory is exhausted long before the layout is.
pub const HEAP_BASE: u64 = SHARED_BASE + SURFACE_SLOTS as u64 * SLOT_SIZE;
pub const HEAP_END: u64 = SCANOUT;
pub const DENIED: u64 = u64::MAX - 3;

pub const UNKNOWN: u64 = u64::MAX;
pub const NO_PROCESS: u64 = u64::MAX - 1;
pub const AGAIN: u64 = u64::MAX - 2;
