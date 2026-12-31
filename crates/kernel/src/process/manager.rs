use super::*;
use crate::memory::heap;
use crate::{
    bsp::Cell,
    sync::{Guard, Mutex, Semaphore},
};
use alloc::vec::Vec;
use kazuos_abi::{
    AGAIN, APP_LAUNCH, APP_TERMINATE, APPS, DESKTOP, DESKTOP_IMAGE, DRIVERS, INVALID, KDM_LOAD,
    KDM_UNLOAD, NO_PROCESS, OUT_OF_MEMORY, SIZES, SURFACE_MAX_H, SURFACE_MAX_W, SURFACE_RESIZE,
    surface_pages,
};
use kazuos_abi::{ALREADY_RUNNING, LAUNCHER_APP, TASKMGR};

// Exactly one desktop thread can submit a request. The boot task owns
// Frames and all process handles. Never pass pointers through the mailbox.
static TASK_MANAGER: Mutex<()> = Mutex::new(());
static LAUNCHER: Mutex<()> = Mutex::new(());
static READY: Semaphore = Semaphore::new(0);
static REPLY: Semaphore = Semaphore::new(0);
static REQUEST: Cell<Option<(u64, u64, u64)>> = Cell::new(None);
static RESULT: Cell<u64> = Cell::new(0);

// Launch headroom. The kernel heap grows on demand and keeps a
// low-water free margin, so this reserve only bites at the heap
// cap or when frames run low. One launch retains a few KiB of kernel heap per
// process (page list, grant and directory map nodes, surface backing
// list, scheduler and child slots) and transiently collects one
// range per live window while placing the surface, about 6 KiB at
// four hundred windows. Reserving 128 KiB keeps more than ten
// launches of metadata, plus fragmentation slack, between the
// pre-check and the heap alloc error handler, so exhaustion reports
// OUT_OF_MEMORY instead of panicking. The frame reserve keeps
// 1 MiB for the desktop, kernel stacks and page tables that a
// launch estimate cannot see.
const KERNEL_HEAP_RESERVE: usize = 128 * 1024;
const FRAME_RESERVE_PAGES: u64 = 256;

// Internal launch and resize failures carry a static reason for the
// log. Memory exhaustion maps to its own code; anything else stays
// AGAIN, the transient failure the desktop already reports.
fn error_code(reason: &str) -> u64 {
    if reason.contains("OOM") {
        OUT_OF_MEMORY
    } else {
        AGAIN
    }
}

pub fn request(op: u64, id: u64, arg: u64) -> u64 {
    if id == 0 {
        return INVALID;
    }
    REQUEST.with(|req| assert!(req.replace((op, id, arg)).is_none()));
    READY.signal();
    REPLY.wait();
    RESULT.with(|result| *result)
}

pub fn desktop_exited() {
    READY.signal()
}

struct Child {
    id: u64,
    pid: u64,
    app: usize,
    // Kernel-owned, released on reap, including fault and forced exit.
    _singleton: Option<Guard<'static, ()>>,
    process: Process,
}
impl Child {
    fn stop(self, reader: &mut Space, frames: &mut Frames, id: u64) {
        scheduler::stop_client(&self.process.thread);
        reader.revoke_grant(frames, id);
        let status = self.process.wait(frames);
        log!(
            "INFO",
            "reap {} pid={} status={}",
            APPS[self.app],
            self.pid,
            status
        );
    }
}

struct DriverChild {
    index: usize,
    pid: u64,
    process: Process,
}

struct Session<'a> {
    kernel: &'a Tables,
    frames: &'a mut Frames,
    info: &'a BootInfo,
    desktop: Process,
    children: Vec<Child>,
    drivers: Vec<DriverChild>,
    next: u64,
    // Pinned stack pages at session start. Kernel stacks and their
    // page tables are permanent per spawned thread.
    stack_idle: usize,
    // Pinned kernel heap pages at session start. Heap growth is
    // permanent, so leak checks account for it like stacks.
    heap_idle: usize,
    // Desktop pages owned at session start. Surface page tables stay
    // mapped for reuse, so growth past this is resident, not leaked.
    owned_idle: u64,
}
impl Session<'_> {
    fn launch(&mut self, id: u64, app: usize) -> Result<u64, &'static str> {
        if app >= APPS.len() {
            return Ok(INVALID);
        }
        // Task Manager and the Launcher are single-instance:
        // selecting either again raises the existing window.
        let singleton = match app {
            TASKMGR => Some(&TASK_MANAGER),
            LAUNCHER_APP => Some(&LAUNCHER),
            _ => None,
        };
        let singleton = match singleton {
            Some(mutex) => {
                let Some(guard) = mutex.try_lock() else {
                    return Ok(ALREADY_RUNNING);
                };
                Some(guard)
            }
            None => None,
        };
        if self.children.iter().any(|c| c.id == id) {
            return Err("window ID busy");
        }
        if self.next > u32::MAX as u64 {
            return Err("PID exhausted");
        }
        if heap::free() < KERNEL_HEAP_RESERVE {
            return Ok(OUT_OF_MEMORY);
        }
        let path = alloc::format!("bin/{}.kxe", APPS[app]);
        let file = archive::executable(archive_bytes(self.info), &path).ok_or("missing app")?;
        // APP_LAUNCH only ever loads KXE apps from /bin. A .kdm
        // driver has the wrong magic here and the wrong path,
        // so it cannot be started as an app.
        let elf = strip_header(file, KXE_MAGIC).ok_or("invalid app header")?;
        let image = Image::parse_at(elf, BASE, END - BASE - STACK - PAGE).ok_or("invalid ELF")?;
        // The surface starts at the app's initial size and grows on
        // resize, so opening many windows costs their actual size,
        // not the maximum window size.
        let (w, h) = SIZES[app];
        let pages = surface_pages(w as u64, h as u64);
        // Estimate every frame the launch will pin or own: surface,
        // ELF segments, user stack, kernel stack, and page tables
        // with slack. Refusing here keeps the infallible pinned
        // stack allocation in the scheduler unreachable on OOM.
        let segments: u64 = image.segments[..image.count]
            .iter()
            .map(|seg| seg.bytes.div_ceil(PAGE))
            .sum();
        let needed = pages + segments + 16 + 16 + 32;
        if self.frames.stats().0 / PAGE < needed + FRAME_RESERVE_PAGES {
            return Ok(OUT_OF_MEMORY);
        }
        let mut space = load(self.kernel, self.frames, &image, elf)?;
        if let Err(e) = space.share(&mut self.desktop.space, self.frames, id, pages) {
            space.release(self.frames);
            return Err(e);
        }
        let pid = self.next;
        let bytes = space.owned_bytes() + pages * PAGE;
        let thread = interrupts::without_interrupts(|| {
            // The Child owns this CR3 until stop and join complete.
            let thread =
                unsafe { scheduler::spawn_user(space.root(), image.entry, END - 8, pid, app) }?;
            scheduler::describe(&thread, Some(id), app, bytes);
            Some(thread)
        });
        let Some(thread) = thread else {
            self.desktop.space.revoke_grant(self.frames, id);
            space.release(self.frames);
            return Err("thread creation OOM");
        };
        self.children.push(Child {
            id,
            pid,
            app,
            _singleton: singleton,
            process: Process { space, thread },
        });
        self.next += 1;
        log!("INFO", "launch {} pid={} bytes={}", path, pid, bytes);
        Ok(pid)
    }

    // Load one catalog driver from /drv/<name>.kdm. The path,
    // extension and KDM header are all verified, and the new
    // process is marked as a driver, which is what permits its
    // KDM claims and device registration. There is no surface
    // and no window: drivers are headless.
    fn load_driver(&mut self, index: usize, pid: u64) -> Result<u64, &'static str> {
        if index >= DRIVERS.len() {
            return Ok(INVALID);
        }
        if self.drivers.iter().any(|d| d.index == index) {
            return Ok(ALREADY_RUNNING);
        }
        if heap::free() < KERNEL_HEAP_RESERVE {
            return Ok(OUT_OF_MEMORY);
        }
        let path = alloc::format!("drv/{}.kdm", DRIVERS[index]);
        let file = archive::executable(archive_bytes(self.info), &path).ok_or("missing driver")?;
        let elf = strip_header(file, KDM_MAGIC).ok_or("invalid driver header")?;
        let image =
            Image::parse_at(elf, BASE, END - BASE - STACK - PAGE).ok_or("invalid driver ELF")?;
        let segments: u64 = image.segments[..image.count]
            .iter()
            .map(|seg| seg.bytes.div_ceil(PAGE))
            .sum();
        if self.frames.stats().0 / PAGE < segments + 48 + FRAME_RESERVE_PAGES {
            return Ok(OUT_OF_MEMORY);
        }
        let space = load(self.kernel, self.frames, &image, elf)?;
        let bytes = space.owned_bytes();
        let thread = interrupts::without_interrupts(|| {
            let thread =
                unsafe { scheduler::spawn_user(space.root(), image.entry, END - 8, pid, 0) }?;
            scheduler::set_driver(&thread);
            scheduler::describe(&thread, None, kazuos_abi::RTC_IMAGE + index, bytes);
            Some(thread)
        });
        let Some(thread) = thread else {
            space.release(self.frames);
            return Err("thread creation OOM");
        };
        let process = Process { space, thread };
        self.drivers.push(DriverChild {
            index,
            pid,
            process,
        });
        log!("INFO", "kdm: loaded {} pid={}", path, pid);
        Ok(pid)
    }
    // Stop one loaded driver and reclaim it. Stopping closes
    // its descriptors, which unregisters its device nodes, and
    // join releases its hardware claims.
    fn unload_driver(&mut self, index: usize) -> u64 {
        if index >= DRIVERS.len() {
            return INVALID;
        }
        let Some(pos) = self.drivers.iter().position(|d| d.index == index) else {
            return NO_PROCESS;
        };
        let driver = self.drivers.swap_remove(pos);
        scheduler::stop_thread(&driver.process.thread);
        let _ = driver.process.wait(self.frames);
        log!(
            "INFO",
            "kdm: unloaded drv/{}.kdm pid={}",
            DRIVERS[index],
            driver.pid
        );
        0
    }

    fn serve(&mut self, op: u64, id: u64, arg: u64) -> u64 {
        match op {
            APP_LAUNCH => self.launch(id, arg as usize).unwrap_or_else(|e| {
                log!("WARN", "launch {}: {}", APPS[arg as usize], e);
                error_code(e)
            }),
            SURFACE_RESIZE => {
                let (w, h) = (arg & 0xffff_ffff, arg >> 32);
                if !(1..=SURFACE_MAX_W).contains(&w) || !(1..=SURFACE_MAX_H).contains(&h) {
                    return INVALID;
                }
                let Some(pos) = self.children.iter().position(|c| c.id == id) else {
                    return NO_PROCESS;
                };
                let child = &mut self.children[pos];
                match child.process.space.grow_shared(
                    &mut self.desktop.space,
                    self.frames,
                    id,
                    surface_pages(w, h),
                ) {
                    Ok(added) => {
                        scheduler::add_bytes_to(&child.process.thread, added * PAGE);
                        0
                    }
                    Err(e) => {
                        log!("WARN", "surface resize id={} {}x{}: {}", id, w, h, e);
                        error_code(e)
                    }
                }
            }
            APP_TERMINATE if self.children.iter().any(|c| c.id == id && c.pid == arg) => {
                let pos = self.children.iter().position(|c| c.id == id).unwrap();
                let child = self.children.swap_remove(pos);
                child.stop(&mut self.desktop.space, self.frames, id);
                0
            }
            APP_TERMINATE => NO_PROCESS,
            KDM_LOAD => {
                let pid = self.next;
                match self.load_driver(arg as usize, pid) {
                    Ok(value) => {
                        if value == ALREADY_RUNNING {
                            log!("WARN", "kdm load {}: already running", arg);
                        }
                        if value == pid {
                            self.next += 1;
                        }
                        value
                    }
                    Err(e) => {
                        log!("WARN", "kdm load {}: {}", arg, e);
                        error_code(e)
                    }
                }
            }
            KDM_UNLOAD => self.unload_driver(arg as usize),
            _ => INVALID,
        }
    }
}

// Returns the permanent pages the session added, desktop stacks and kernel heap growth included.
pub fn desktop(info: &BootInfo, kernel: &Tables, frames: &mut Frames) -> u64 {
    let before = frames.stats();
    let stack_before = scheduler::stack_pages();
    let heap_before = heap::pinned_pages();
    let elf = binary(info, "bin/desktop.kxe", KXE_MAGIC);
    let image = Image::parse_at(elf, BASE, END - BASE - STACK - PAGE).expect("invalid desktop");
    let mut space = load(kernel, frames, &image, elf).expect("load desktop");
    space
        .display(frames, &info.framebuffer)
        .expect("desktop memory");
    crate::devices::setup(info.framebuffer, info.clock);
    // The desktop owns the framebuffer from here; kernel logs stay on
    // serial until the session ends. The panic screen still draws.
    crate::debug::set_session(true);
    let desktop = interrupts::without_interrupts(|| {
        let p = Process::start(space, image.entry, DESKTOP);
        scheduler::describe(&p.thread, None, DESKTOP_IMAGE, p.space.owned_bytes());
        p
    });
    let mut session = Session {
        kernel,
        frames,
        info,
        desktop,
        children: Vec::new(),
        drivers: Vec::new(),
        next: DESKTOP + 1,
        stack_idle: scheduler::stack_pages(),
        heap_idle: heap::pinned_pages(),
        owned_idle: 0,
    };
    session.owned_idle = session.desktop.space.owned_bytes();
    // The RTC driver runs for the whole session and publishes
    // /dev/rtc. It loads through the same path as KDM_LOAD,
    // keeping its fixed PID 3.
    let loaded = session
        .load_driver(0, kazuos_abi::RTC_PID)
        .expect("load rtc driver");
    assert_eq!(loaded, kazuos_abi::RTC_PID);
    // The leak check baseline includes the session driver, as
    // it did when the kernel started it before the desktop.
    let idle = session.frames.stats();
    session.stack_idle = scheduler::stack_pages();
    session.heap_idle = heap::pinned_pages();
    loop {
        READY.wait();
        let Some((op, id, arg)) = REQUEST.with(Option::take) else {
            break;
        };
        let value = session.serve(op, id, arg);
        if session.children.is_empty() {
            // Surface page tables stay mapped in the desktop for reuse,
            // snapshots live in its dynamic heap, and kernel stacks are
            // permanent, so account for all three instead of expecting
            // the exact idle frame count.
            let (free, used) = session.frames.stats();
            let permanent = (session.desktop.space.owned_bytes() - session.owned_idle) / PAGE
                + heap_pages(session.desktop.space.root()) as u64
                + (scheduler::stack_pages() - session.stack_idle) as u64
                + (heap::pinned_pages() - session.heap_idle) as u64;
            let permanent = permanent * PAGE;
            assert_eq!((free + permanent, used - permanent), idle, "app frame leak");
        }
        RESULT.with(|r| *r = value);
        REPLY.signal();
    }
    for child in core::mem::take(&mut session.children) {
        let id = child.id;
        child.stop(&mut session.desktop.space, session.frames, id)
    }
    // Drivers serve until the session ends, then each is
    // unloaded: stopped, device nodes unregistered, claims
    // released, and reclaimed like any other process. This runs
    // before the desktop wait moves the desktop out of session.
    while let Some(driver) = session.drivers.first() {
        let index = driver.index;
        session.unload_driver(index);
    }
    let code = session.desktop.wait(session.frames);
    crate::debug::set_session(false);
    assert_eq!(code, 0, "desktop failed");
    // Kernel stacks, their page tables and any kernel heap growth stay mapped for every thread
    // spawned in the session, including the desktop itself. Everything
    // else must be returned.
    let (free, used) = frames.stats();
    let stack_pages = (scheduler::stack_pages() - stack_before) as u64;
    let permanent = (stack_pages + (heap::pinned_pages() - heap_before) as u64) * PAGE;
    assert_eq!(
        (free + permanent, used - permanent),
        before,
        "desktop memory leak"
    );
    log!(
        "INFO",
        "Ring 3: /dev/input/mouse and keyboard, GUI interaction + surface reap OK"
    );
    stack_pages + (heap::pinned_pages() - heap_before) as u64
}
