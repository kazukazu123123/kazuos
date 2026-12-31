#![no_std]
// INT 0x80: RAX number, RDI/RSI/RDX arguments. Result in RAX, payload in RDX/RCX.
pub const EXIT: u64 = 0;
pub const YIELD: u64 = 1;
pub const GET_PID: u64 = 2;
pub const MONOTONIC_NS: u64 = 3;
// Named IPC channels form one block. IPC_CREATE registers a name
// (1 to 32 bytes of [a-z0-9_-]) and returns the creator fd, the
// only end that may IPC_RECEIVE. IPC_OPEN returns a sender fd for
// an existing name. IPC_SEND takes an fd and a 64-bit value; the
// kernel attaches the sender PID and image. IPC_RECEIVE takes the
// creator fd and returns 0 with the packed sender (PID in the low
// 32 bits, image in the high 32) in RDX and the value in RCX.
// IPC_CLOSE closes either end; closing the creator end removes
// the name. IPC fds share the per-process file descriptor table.
pub const IPC_CREATE: u64 = 4;
pub const IPC_OPEN: u64 = 5;
pub const IPC_SEND: u64 = 6;
pub const IPC_RECEIVE: u64 = 7;
pub const IPC_CLOSE: u64 = 8;
pub const SURFACE_INFO: u64 = 9;
pub const FILE_OPEN: u64 = 10;
pub const FILE_READ: u64 = 11;
pub const FILE_CLOSE: u64 = 12;
// DIR_READ: RDI=fd, RSI=name buffer, RDX=buffer length. Writes one
// entry name per call and returns its length, with the kind in RDX
// and the file size in RCX; 0 at the end of the directory.
// FILE_INFO: RDI=fd. Returns 0 with the kind in RDX and size in RCX.
pub const DIR_READ: u64 = 13;
pub const FILE_INFO: u64 = 14;
pub const WAIT_EVENT: u64 = 15;
pub const INPUT_NEXT_FD: u64 = 16;
pub const KEYBOARD: &str = "/dev/input/keyboard";
pub const MOUSE: &str = "/dev/input/mouse";
pub const BAD_FD: u64 = u64::MAX - 4;
pub const INVALID: u64 = u64::MAX - 5;
pub const NOT_FOUND: u64 = u64::MAX - 6;
pub const IDLE_PID: u64 = 0;
pub const INIT_PID: u64 = 1;
pub const DESKTOP: u64 = 10;
pub const DISPLAY_MODE: u64 = 17;
pub const DISPLAY_PRESENT: u64 = 18;
pub const BOOT_CLOCK: u64 = 19;
pub const SCANOUT: u64 = 0x4000_0000_0000 + (258 << 30);
pub const WORK: u64 = 0x4000_0000_0000 + (259 << 30);
mod apps;
pub use apps::{APPS, SIZES};
// Window IDs are monotonic desktop-chosen values, independent of image
// indices and of the address a surface happens to occupy. Surfaces are
// allocated dynamically in the shared region below at a 64 MiB stride and
// freed when the window closes, so concurrent windows are bounded by
// physical memory, not by a fixed slot count in the address layout. A
// surface starts at the app's initial size and grows on resize, so
// width and height clamp independently. The compositor clamps the
// client size to the screen; the SURFACE_MAX bounds below are only a
// kernel sanity cap on a single surface, not a window size limit.
pub const IPC_CAPACITY: usize = 256;
pub const IPC_NAME_MAX: usize = 32;
// The compositor channel every client opens, and the prefix of
// the per-window channel each client creates for itself.
pub const DESKTOP_CHANNEL: &str = "desktop";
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
pub const FILES: usize = 4;
// Image indices for processes that are not launchable applications. These
// share the image field of GET_PROCESS_INFO results, not window IDs.
pub const DESKTOP_IMAGE: usize = 5;
pub const INIT_IMAGE: usize = 6;
pub const IDLE_IMAGE: usize = 7;
pub const APP_LAUNCH: u64 = 20;
pub const APP_TERMINATE: u64 = 21;
pub const GET_PROCESS_INFO: u64 = 22;
pub const START_SESSION: u64 = 23;
pub const LOG_WRITE: u64 = 24;
pub const MEM_ALLOC: u64 = 25;
pub const MEM_FREE: u64 = 26;
pub const SURFACE_RESIZE: u64 = 27;
// Desktop / taskmgr only. Returns used frame bytes in RAX, free frame
// bytes in RDX and their sum, the usable RAM total, in RCX.
pub const MEMORY_INFO: u64 = 28;
pub const FILE_KIND_FILE: u64 = 0;
pub const FILE_KIND_DIR: u64 = 1;
pub const FILE_KIND_DEVICE: u64 = 2;
pub const FILE_KIND_IPC: u64 = 3;
// Per-process descriptor limit; fds start at 3.
pub const MAX_FDS: usize = 16;
pub const SURFACE_MAX_W: u64 = 4096;
pub const SURFACE_MAX_H: u64 = 4096;
// Pages backing a w by h ARGB8888 surface.
pub const fn surface_pages(w: u64, h: u64) -> u64 {
    (w * h * 4).div_ceil(4096)
}
pub const SURFACE_MAX_PAGES: u64 = surface_pages(SURFACE_MAX_W, SURFACE_MAX_H);
pub const SHARED_BASE: u64 = 0x4000_0020_0000;
pub const SHARED_END: u64 = 0x4000_0000_0000 + (256 << 30);
// One stride holds a full SURFACE_MAX_W by SURFACE_MAX_H surface.
pub const SURFACE_STRIDE: u64 = 0x400_0000;
// Dynamic heap region above the shared surface region. MEM_ALLOC maps
// private RW+NX pages here and MEM_FREE unmaps them. The region is
// 1 GiB of address space per process, so physical memory is exhausted
// long before the layout is.
pub const HEAP_BASE: u64 = SHARED_END;
pub const HEAP_END: u64 = HEAP_BASE + (1 << 30);
pub const DENIED: u64 = u64::MAX - 3;

pub const UNKNOWN: u64 = u64::MAX;
pub const NO_PROCESS: u64 = u64::MAX - 1;
pub const AGAIN: u64 = u64::MAX - 2;
// Memory exhaustion, kept distinct from AGAIN (a transient empty or
// full queue) so callers can tell "retry later" from "free something
// first". APP_LAUNCH, SURFACE_RESIZE and MEM_ALLOC return it when
// frames, address space or the kernel heap run out.
pub const OUT_OF_MEMORY: u64 = u64::MAX - 8;
pub const IS_DIRECTORY: u64 = u64::MAX - 9;
pub const NOT_DIRECTORY: u64 = u64::MAX - 10;
pub const TOO_MANY_FILES: u64 = u64::MAX - 11;
pub const ALREADY_EXISTS: u64 = u64::MAX - 12;
