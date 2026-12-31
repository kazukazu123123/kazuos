// Fixed initramfs catalog, shared with the host image builder. Indices are not PIDs.
pub const APPS: [&str; 7] = [
    "notes",
    "calculator",
    "paint",
    "taskmgr",
    "files",
    "klogviewer",
    "launcher",
];
// KDM driver catalog, loaded from /drv/<name>.kdm by KDM_LOAD
// only. Indices are driver indices, not app indices or PIDs.
pub const DRIVERS: [&str; 1] = ["rtc"];
// Initial client size per app, shared by the kernel surface
// allocation, the compositor window, and the client runtime. The
// host image builder includes this file for APPS and DRIVERS.
#[allow(dead_code)]
pub const SIZES: [(i32, i32); 7] = [
    (464, 304),
    (208, 222),
    (476, 318),
    (560, 272),
    (520, 340),
    (640, 400),
    (232, 228),
];
