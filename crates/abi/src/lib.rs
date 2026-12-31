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
// FILE_WRITE: RDI=fd, RSI=buffer, RDX=length. Only device fds
// accept writes; regular files are read-only (READ_ONLY) and a
// directory returns IS_DIRECTORY. /dev/null and /dev/zero discard
// writes and return the count (at most 64 KiB per call).
// FILE_IOCTL: RDI=fd, RSI=request, RDX=argument. Request 0
// (IOCTL_INFO) returns the kind in RDX and size in RCX, like
// FILE_INFO. Device-specific requests (a future audio format
// negotiation, for example) are numbered per device class;
// unknown requests return INVALID.
pub const FILE_WRITE: u64 = 12;
pub const FILE_IOCTL: u64 = 13;
pub const IOCTL_INFO: u64 = 0;
pub const FILE_CLOSE: u64 = 14;
// DIR_READ: RDI=fd, RSI=name buffer, RDX=buffer length. Writes one
// entry name per call and returns its length, with the kind in RDX
// and the file size in RCX; 0 at the end of the directory.
// FILE_INFO: RDI=fd. Returns 0 with the kind in RDX and size in RCX.
pub const DIR_READ: u64 = 15;
pub const FILE_INFO: u64 = 16;
pub const WAIT_EVENT: u64 = 17;
pub const INPUT_NEXT_FD: u64 = 18;
pub const KEYBOARD: &str = "/dev/input/keyboard";
pub const MOUSE: &str = "/dev/input/mouse";
pub const DEV_NULL: &str = "/dev/null";
pub const DEV_ZERO: &str = "/dev/zero";
// Kernel log ring buffer, read-only. Kernel log lines only;
// app LOG_WRITE text goes to serial and never lands here.
pub const DEV_KLOG: &str = "/dev/klog";
pub const BAD_FD: u64 = u64::MAX - 4;
pub const INVALID: u64 = u64::MAX - 5;
pub const NOT_FOUND: u64 = u64::MAX - 6;
pub const IDLE_PID: u64 = 0;
pub const INIT_PID: u64 = 1;
pub const DESKTOP: u64 = 10;
// The RTC driver process, started by the kernel with the session.
pub const RTC_PID: u64 = 3;
pub const DEV_RTC: &str = "/dev/rtc";
pub const DISPLAY_MODE: u64 = 19;
pub const DISPLAY_PRESENT: u64 = 20;
pub const BOOT_CLOCK: u64 = 21;
pub const SCANOUT: u64 = 0x4000_0000_0000 + (258 << 30);
pub const WORK: u64 = 0x4000_0000_0000 + (259 << 30);
mod apps;
pub use apps::{APPS, DRIVERS, SIZES};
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
pub const KLOGVIEWER: usize = 5;
pub const LAUNCHER_APP: usize = 6;
// Image indices for processes that are not launchable applications. These
// share the image field of GET_PROCESS_INFO results, not window IDs.
pub const DESKTOP_IMAGE: usize = 7;
pub const INIT_IMAGE: usize = 8;
pub const IDLE_IMAGE: usize = 9;
pub const RTC_IMAGE: usize = 10;
pub const APP_LAUNCH: u64 = 22;
pub const APP_TERMINATE: u64 = 23;
pub const GET_PROCESS_INFO: u64 = 24;
pub const START_SESSION: u64 = 25;
pub const LOG_WRITE: u64 = 26;
pub const MEM_ALLOC: u64 = 27;
pub const MEM_FREE: u64 = 28;
pub const SURFACE_RESIZE: u64 = 29;
// Desktop / taskmgr only. Returns used frame bytes in RAX, free frame
// bytes in RDX and their sum, the usable RAM total, in RCX.
pub const MEMORY_INFO: u64 = 30;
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
pub const READ_ONLY: u64 = u64::MAX - 13;
// KazuOS Driver Module (KDM): a Ring 3 driver claims hardware
// resources from the kernel and is then the only process that may
// touch them. KDM_CLAIM / KDM_RELEASE take RDI=kind, RSI=base,
// RDX=length (for KDM_IRQ, RSI is the IRQ number and RDX is 0).
// An MMIO claim also maps the range UC into the caller and returns
// the user address in RDX. KDM_PORT_READ / KDM_PORT_WRITE take
// RDI=port and RSI=width in bytes (1, 2 or 4); the write value is
// in RDX. Port I/O is mediated by the kernel, so no IOPB is
// granted. KDM_IRQ_WAIT takes RDI=IRQ: it consumes one pending
// interrupt and returns 0, or AGAIN when none is pending; a
// pending claimed IRQ also wakes WAIT_EVENT, so drivers wait
// there and then take the interrupt. Overlapping claims return
// ALREADY_EXISTS, kernel-owned resources DENIED, and every KDM
// call from a process not loaded as a driver DENIED. Claims are released on
// process exit.
pub const KDM_CLAIM: u64 = 31;
pub const KDM_RELEASE: u64 = 32;
pub const KDM_PORT_READ: u64 = 33;
pub const KDM_PORT_WRITE: u64 = 34;
pub const KDM_IRQ_WAIT: u64 = 35;
pub const KDM_PORTS: u64 = 0;
pub const KDM_IRQ: u64 = 1;
pub const KDM_MMIO: u64 = 2;
// Device registration: a driver publishes a node under /dev and
// the kernel forwards file operations on it to the driver.
// KDM_REGISTER_DEVICE takes RDI=name start, RSI=length, and
// RDX=an optional KDM_DEVICE_NAME_MAX byte out buffer (0 to
// skip). The name is relative to /dev, 1 to 48 bytes of
// [a-z0-9_-] components separated by single slashes
// (audio/card0d1p is the shape a future audio node takes); the
// built-in input, null and zero names are reserved, and a taken
// exact name returns ALREADY_EXISTS. A name ending in '#', as in
// rtc#, asks for auto-numbering instead: the kernel appends the
// lowest free decimal number to the prefix (rtc0, rtc1, ...,
// reusing numbers freed by unregistering), so same-kind devices
// never collide. The assigned name is copied to the out buffer
// and its length returns in RDX. It returns a registration fd
// in the shared descriptor table; closing it, or the driver
// exiting, removes
// the node and completes pending requests with NOT_FOUND. The
// node appears in DIR_READ listings of /dev (and of any implied
// parent directory) and FILE_INFO reports it as a device.
// FILE_OPEN on the node gives an ordinary fd. FILE_READ,
// FILE_WRITE and FILE_IOCTL (except the kernel-answered
// IOCTL_INFO) submit one request per fd and return AGAIN while
// it is in flight; repeating the same call polls for the reply,
// so the runtime wrappers wait in WAIT_EVENT and retry, which
// makes the operations blocking for callers. Payloads are at
// most KDM_DEVICE_MAX bytes per request. A request the driver
// does not answer within five seconds completes with AGAIN.
// KDM_DEVICE_REQUEST takes RDI=registration fd, RSI=buffer,
// RDX=buffer length. It returns the request ID, with the
// operation in the low byte of RDX and the per-open handle above
// it, and the argument in RCX: the read capacity, the write
// length, or the ioctl request. The buffer receives the write
// payload, or the ioctl argument as a little-endian u64. An
// empty queue returns AGAIN; the driver waits in WAIT_EVENT,
// which a queued request wakes. KDM_DEVICE_REPLY takes
// RDI=request ID, RSI=buffer, RDX=length. The first eight bytes
// of the buffer are the result (a byte count, or an error code)
// and the rest is read data; for an ioctl the data is the two
// return values, RDX then RCX, as little-endian u64s. A close
// operation needs no reply. Only the registering process may
// take requests or reply, and only driver processes may register.
pub const KDM_REGISTER_DEVICE: u64 = 36;
pub const KDM_DEVICE_REQUEST: u64 = 37;
pub const KDM_DEVICE_REPLY: u64 = 38;
pub const KDM_DEVICE_NAME_MAX: usize = 48;
pub const KDM_DEVICE_MAX: usize = 4096;
pub const KDM_OP_READ: u64 = 1;
pub const KDM_OP_WRITE: u64 = 2;
pub const KDM_OP_IOCTL: u64 = 3;
pub const KDM_OP_CLOSE: u64 = 4;
// RTC device ioctl: RDX is seconds since midnight and RCX is
// the date packed as year << 32 | month << 16 | day. Reading
// /dev/rtc returns an HH:MM:SS line instead.
pub const RTC_IOCTL_TIME: u64 = 1;
// KDM_LOAD / KDM_UNLOAD manage catalog drivers. KDM_LOAD takes
// RDI=driver index into DRIVERS and loads /drv/<name>.kdm,
// verifying the .kdm extension, the /drv placement and the KDM
// header; it returns the driver PID, or ALREADY_RUNNING when
// that driver is already loaded. KDM_UNLOAD takes the same
// index, stops the driver, unregisters its device nodes,
// releases its claims and reclaims it; an unloaded driver
// returns NO_PROCESS. Both are desktop-only: the compositor is
// the session owner, and ordinary apps get DENIED. A process
// loaded this way is marked as a driver, which is what allows
// KDM_CLAIM and KDM_REGISTER_DEVICE; there is no image
// allowlist. Init keeps bootstrap access for its selftest.
// APP_LAUNCH never loads a driver: its catalog is /bin/*.kxe
// only, and the KXE header check rejects a renamed .kdm.
pub const KDM_LOAD: u64 = 39;
pub const KDM_UNLOAD: u64 = 40;
// Desktop / taskmgr only. Returns global CPU time buckets in ACPI
// PM timer ticks: kernel in RAX, user in RDX, idle in RCX. Kernel
// includes syscall and interrupt handling on behalf of user
// processes; idle is the idle thread's HLT time.
pub const CPU_INFO: u64 = 41;
// MMIO claims map here, above the dynamic heap region.
pub const KDM_MMIO_BASE: u64 = HEAP_END;
pub const KDM_MMIO_END: u64 = KDM_MMIO_BASE + (64 << 20);
