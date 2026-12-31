use crate::{
    arch::{
        self, interrupts,
        paging::{RW, Tables},
    },
    bsp::Cell,
    memory::Frames,
    time,
};
use alloc::vec::Vec;
use kazuos_boot_protocol::PAGE;
// Boot worker and idle are reserved; init, desktop and every GUI client
// receive a permanent thread slot lazily, so the thread count is unbounded.
const RESERVED: usize = 2;
const IDLE: usize = 1;
const STACK: u64 = 64 * 1024;
fn top(id: usize) -> u64 {
    0xffff_b000_0000_0000 + (id as u64) * (STACK + PAGE)
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Free,
    Ready,
    Sleep(u64),
    Event(u64),
    Waiting(usize),
    Done,
}
struct Task {
    saved: u64,
    state: State,
    entry: Option<fn()>,
    root: u64,
    status: u64,
    pid: u64,
    image: Option<usize>,
    // Loaded through KDM_LOAD (or by the kernel at session
    // start) from a .kdm file. This, not an image allowlist,
    // is what permits KDM claims and device registration.
    driver: bool,
    slot: Option<u64>,
    bytes: u64,
    ticks: u64,
    files: crate::fs::Files,
}
impl Task {
    fn empty() -> Self {
        Self {
            saved: 0,
            state: State::Free,
            entry: None,
            root: 0,
            status: 0,
            pid: kazuos_abi::NO_PROCESS,
            image: None,
            driver: false,
            slot: None,
            bytes: 0,
            ticks: 0,
            files: crate::fs::Files::empty(),
        }
    }
}
// What the CPU is doing between accounting points. Trap entry and
// exit move between these, so syscall and interrupt time lands in
// Kernel even when it runs on behalf of a user process, and the
// idle thread's HLT lands in Idle instead of Kernel.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Kernel,
    User,
    Idle,
}
struct Scheduler {
    current: usize,
    last_sample: u32,
    mode: Mode,
    kernel_ticks: u64,
    user_ticks: u64,
    idle_ticks: u64,
    slots: Vec<Task>,
}
static RUN: Cell<Scheduler> = Cell::new(Scheduler {
    current: 0,
    last_sample: 0,
    mode: Mode::Kernel,
    kernel_ticks: 0,
    user_ticks: 0,
    idle_ticks: 0,
    slots: Vec::new(),
});

fn idle() {
    loop {
        arch::hlt()
    }
}

pub fn init(pt: &mut Tables, frames: &mut Frames) {
    unsafe { arch::paging::publish(pt, frames) };
    // Map the permanent stacks for the reserved boot/idle slots only.
    for id in 1..RESERVED {
        stack(pt, frames, id);
    }
    RUN.with(|s| {
        s.slots = (0..RESERVED).map(|_| Task::empty()).collect();
        s.last_sample = crate::hal::timer::sample();
        s.slots[0].root = arch::paging::current_root();
        s.slots[0].state = State::Ready;
        s.slots[IDLE] = Task {
            saved: unsafe { arch::initial(top(IDLE), idle) },
            pid: kazuos_abi::IDLE_PID,
            image: Some(kazuos_abi::IDLE_IMAGE),
            driver: false,
            slot: None,
            bytes: STACK,
            state: State::Ready,
            ..Task::empty()
        };
    });
}
// Pinned pages held by kernel stacks and the intermediate tables that
// mapping them created. Both stay mapped for the whole session, so leak
// checks account for the growth instead of expecting exact frame counts.
static STACK_PAGES: Cell<usize> = Cell::new(0);
pub fn stack_pages() -> usize {
    STACK_PAGES.with(|pages| *pages)
}
// A slot's stack is permanent, with an unmapped lower guard page.
fn stack(pt: &mut Tables, frames: &mut Frames, id: usize) {
    let start = top(id) - STACK;
    assert!(pt.translate(start - PAGE).is_none());
    let tables = pt.created_tables();
    for v in (start..top(id)).step_by(PAGE as usize) {
        let p = frames.pin();
        unsafe { pt.map(frames, v, p, RW, false) }
    }
    let grown = (STACK / PAGE) as usize + pt.created_tables() - tables;
    STACK_PAGES.with(|pages| *pages += grown);
}
// The scheduler's own view of the kernel page tables and frames.
unsafe fn take_kernel() -> (&'static mut Tables, &'static mut Frames) {
    unsafe { arch::paging::take() }
}

pub fn schedule(saved: u64) -> u64 {
    RUN.with(|s| {
        // The timer can fire before init has created the reserved slots.
        if s.slots.len() <= IDLE || s.slots[IDLE].state == State::Free {
            return saved;
        }
        s.account();
        s.slots[s.current].saved = saved;
        let now = time::now_ns();
        for task in &mut s.slots {
            if matches!(task.state, State::Sleep(deadline)|State::Event(deadline) if deadline<=now)
            {
                task.state = State::Ready
            }
        }
        let n = s.slots.len();
        let next = (1..n)
            .map(|i| (s.current + i) % n)
            .find(|&id| id != IDLE && s.slots[id].state == State::Ready)
            .unwrap_or(IDLE);
        let root = s.slots[next].root;
        // Each address space shares the BSP stacks, descriptors and kernel image.
        unsafe {
            if next != 0 {
                arch::kernel_stack(top(next))
            }
            arch::paging::switch(if root == 0 { s.slots[0].root } else { root });
        }
        s.current = next;
        s.slots[next].saved
    })
}

pub struct Thread(usize);
pub fn spawn(entry: fn()) -> Option<Thread> {
    let id = RUN.with(|s| {
        let id = s.slots.len();
        s.slots.push(Task::empty());
        id
    });
    // Map the permanent stack before the task becomes Ready. The boot
    // task owns the kernel tables and frames for the whole session.
    interrupts::without_interrupts(|| {
        let (pt, frames) = unsafe { take_kernel() };
        stack(pt, frames, id);
    });
    RUN.with(|s| {
        let saved = unsafe { arch::initial(top(id), bootstrap) };
        s.slots[id] = Task {
            saved,
            state: State::Ready,
            entry: Some(entry),
            ..Task::empty()
        };
        Some(Thread(id))
    })
}

/// The process retains its private mappings until join completes.
pub unsafe fn spawn_user(
    root: u64,
    entry: u64,
    user_stack: u64,
    pid: u64,
    image: usize,
) -> Option<Thread> {
    // The kernel stack pins its pages infallibly once the slot
    // exists, so refuse before creating one when the frames for the
    // stack and its page tables are not there. Callers turn the
    // None into OUT_OF_MEMORY instead of panicking on pinned frames.
    let stack_pages = STACK / PAGE + 8;
    let available = interrupts::without_interrupts(|| {
        let (_pt, frames) = unsafe { take_kernel() };
        frames.stats().0 / PAGE >= stack_pages
    });
    if !available {
        return None;
    }
    let id = RUN.with(|s| {
        let id = s.slots.len();
        s.slots.push(Task::empty());
        id
    });
    interrupts::without_interrupts(|| {
        let (pt, frames) = unsafe { take_kernel() };
        stack(pt, frames, id);
    });
    RUN.with(|s| {
        let saved = unsafe { arch::user_frame(top(id), entry, user_stack, pid) };
        s.slots[id] = Task {
            saved,
            state: State::Ready,
            root,
            pid,
            // Set at spawn so IPC sender identity is correct from
            // the first message, before describe() adds slot/bytes.
            image: Some(image),
            driver: false,
            ..Task::empty()
        };
        Some(Thread(id))
    })
}

pub fn set_driver(thread: &Thread) {
    RUN.with(|s| s.slots[thread.0].driver = true);
}
// Whether the current process was loaded as a KDM driver. Init
// is the bootstrap exception, checked by PID at the call sites.
pub fn is_driver() -> bool {
    RUN.with(|s| s.slots[s.current].driver)
}
pub fn describe(thread: &Thread, slot: Option<u64>, image: usize, bytes: u64) {
    RUN.with(|s| {
        let t = &mut s.slots[thread.0];
        t.slot = slot;
        t.image = Some(image);
        t.bytes = bytes;
    })
}
impl Scheduler {
    // Charge every slice, including sub-10ms work ending in WAIT_EVENT or YIELD.
    // The periodic LAPIC interrupt bounds the interval across PM timer wraps.
    fn account(&mut self) {
        let now = crate::hal::timer::sample();
        let delta = u64::from(crate::hal::timer::elapsed(self.last_sample, now));
        self.last_sample = now;
        let current = &mut self.slots[self.current];
        current.ticks = current.ticks.saturating_add(delta);
        let bucket = match self.mode {
            Mode::Kernel => &mut self.kernel_ticks,
            Mode::User => &mut self.user_ticks,
            Mode::Idle => &mut self.idle_ticks,
        };
        *bucket = bucket.saturating_add(delta);
    }
}
// Trap entry: charge the slice that just ended to the mode it ran
// in, then everything until the matching exit is kernel time.
pub fn enter_kernel() {
    RUN.with(|s| {
        if s.slots.len() <= IDLE {
            return;
        }
        s.account();
        s.mode = Mode::Kernel;
    });
}
// Trap exit: charge the kernel slice, then the resumed frame runs
// as user, idle HLT, or a kernel thread depending on where it lands.
pub fn leave_kernel(user: bool) {
    RUN.with(|s| {
        if s.slots.len() <= IDLE {
            return;
        }
        s.account();
        s.mode = if user {
            Mode::User
        } else if s.current == IDLE {
            Mode::Idle
        } else {
            Mode::Kernel
        };
    });
}
// CPU_INFO reports the global mode buckets for the task manager's
// Performance tab. Same permission as GET_PROCESS_INFO. Returns
// kernel ticks in RAX, user ticks in RDX and idle ticks in RCX,
// all in ACPI PM timer counts like the per-process ticks.
pub fn cpu_info() -> (u64, u64, u64, bool) {
    RUN.with(|s| {
        if !matches!(
            s.slots[s.current].image,
            Some(kazuos_abi::TASKMGR | kazuos_abi::DESKTOP_IMAGE)
        ) {
            return (kazuos_abi::DENIED, 0, 0, false);
        }
        s.account();
        (s.kernel_ticks, s.user_ticks, s.idle_ticks, false)
    })
}
// GET_PROCESS_INFO enumerates live described processes by index, in spawn
// order. Enumeration ends at the first index with no process, so callers
// never need a fixed process count.
pub fn process_info(index: usize) -> (u64, u64, u64, bool) {
    RUN.with(|s| {
        if !matches!(
            s.slots[s.current].image,
            Some(kazuos_abi::TASKMGR | kazuos_abi::DESKTOP_IMAGE)
        ) {
            return (kazuos_abi::DENIED, 0, 0, false);
        }
        let Some(t) = s
            .slots
            .iter()
            .filter(|t| t.image.is_some() && t.state != State::Done)
            .nth(index)
        else {
            return (kazuos_abi::NO_PROCESS, 0, 0, false);
        };
        let (pid, bytes, image) = (t.pid, t.bytes, t.image.unwrap());
        if pid == s.slots[s.current].pid {
            s.account()
        }
        let ticks = s.slots.iter().find(|t| t.pid == pid).map_or(0, |t| t.ticks);
        (pid, kazuos_abi::process_data(bytes, image), ticks, false)
    })
}

// MEMORY_INFO reports physical frame use for the task manager's
// Performance tab. It carries the same permission as GET_PROCESS_INFO.
pub fn memory_info() -> (u64, u64, u64, bool) {
    let allowed = RUN.with(|s| {
        matches!(
            s.slots[s.current].image,
            Some(kazuos_abi::TASKMGR | kazuos_abi::DESKTOP_IMAGE)
        )
    });
    if !allowed {
        return (kazuos_abi::DENIED, 0, 0, false);
    }
    // The boot task owns the frames for the whole session, as in spawn.
    // Reading the counters with interrupts off keeps the pair consistent
    // against frame allocation in interrupt context.
    let (free, used) = interrupts::without_interrupts(|| {
        let (_, frames) = unsafe { take_kernel() };
        frames.stats()
    });
    (used, free, used + free, false)
}

// Ordinary GUI clients can suspend only at a completed trap boundary. They
// never park with live kernel resources. The desktop itself is not cancellable.
pub fn stop_client(thread: &Thread) {
    RUN.with(|s| {
        assert_ne!(thread.0, s.current);
        let t = &mut s.slots[thread.0];
        assert!(t.slot.is_some());
        assert!(matches!(
            t.state,
            State::Ready | State::Event(_) | State::Done
        ));
        t.state = State::Done;
    })
}

// Force-stop a headless process (a driver) that owns no window
// slot. Its descriptors close and claims release at join.
pub fn stop_thread(thread: &Thread) {
    RUN.with(|s| {
        assert_ne!(thread.0, s.current);
        let t = &mut s.slots[thread.0];
        if t.state != State::Done {
            t.state = State::Done;
            t.files.clear();
        }
    })
}

pub fn files<R>(f: impl FnOnce(&mut crate::fs::Files) -> R) -> R {
    RUN.with(|s| f(&mut s.slots[s.current].files))
}
pub fn wait_event(ns: u64) {
    // Called from the syscall gate with IF clear. Check and suspend atomically.
    RUN.with(|s| {
        let task = &mut s.slots[s.current];
        if !task.files.ipc_pending()
            && !crate::kdm::pending(task.pid)
            && !(task.pid == kazuos_abi::DESKTOP && crate::input::front().is_some())
        {
            task.state = State::Event(time::now_ns().saturating_add(ns));
        }
    })
}
pub fn input_ready() {
    RUN.with(|s| {
        for t in &mut s.slots {
            if t.pid == kazuos_abi::DESKTOP && matches!(t.state, State::Event(_)) {
                t.state = State::Ready
            }
        }
    })
}
pub fn pid() -> u64 {
    RUN.with(|s| s.slots[s.current].pid)
}
// Keep the GET_PROCESS_INFO memory figure honest as the current process
// grows and shrinks its dynamic heap.
// Charge surface growth to the client that owns the window. The
// compositor submits the request, so the current task is not the
// one whose byte count changes.
pub fn add_bytes_to(thread: &Thread, delta: u64) {
    RUN.with(|s| {
        let t = &mut s.slots[thread.0];
        t.bytes = t.bytes.saturating_add(delta);
    })
}
pub fn add_bytes(delta: i64) {
    RUN.with(|s| {
        let task = &mut s.slots[s.current];
        task.bytes = if delta >= 0 {
            task.bytes.saturating_add(delta as u64)
        } else {
            task.bytes.saturating_sub((-delta) as u64)
        };
    })
}
pub fn image() -> u64 {
    RUN.with(|s| {
        let task = &s.slots[s.current];
        // The fixed boot processes may run before describe() lands,
        // so their image follows from the PID alone.
        match task.image {
            Some(image) => image as u64,
            None if task.pid == kazuos_abi::DESKTOP => kazuos_abi::DESKTOP_IMAGE as u64,
            None if task.pid <= 2 => kazuos_abi::INIT_IMAGE as u64,
            None => u32::MAX as u64,
        }
    })
}
// Wake a task parked in WAIT_EVENT after a message lands in one
// of its creator channels.
pub fn wake_pid(pid: u64) {
    RUN.with(|s| {
        for task in &mut s.slots {
            if task.pid == pid && matches!(task.state, State::Event(_)) {
                task.state = State::Ready;
            }
        }
    })
}

pub fn terminate(status: u64) {
    assert!(!interrupts::are_enabled());
    let id = RUN.with(|s| {
        let t = &mut s.slots[s.current];
        t.state = State::Done;
        t.status = status;
        t.files.clear();
        s.current
    });
    // Hardware claims die with the process, while its CR3 is
    // still active so MMIO mappings can be unmapped.
    crate::kdm::release_all(pid(), true);
    wake(id);
    match pid() {
        kazuos_abi::DESKTOP => crate::process::desktop_exited(),
        kazuos_abi::INIT_PID => crate::process::init_exited(),
        _ => {}
    }
}

fn bootstrap() {
    let entry = RUN.with(|s| s.slots[s.current].entry.take().unwrap());
    entry();
    interrupts::disable();
    terminate(0);
    arch::reschedule();
    unreachable!()
}
pub fn join(thread: Thread) -> u64 {
    interrupts::without_interrupts(|| {
        while !RUN.with(|s| s.slots[thread.0].state == State::Done) {
            park(thread.0)
        }
        // A forced stop never ran terminate, so release its
        // claims here; its MMIO mappings die with the space.
        let pid = RUN.with(|s| s.slots[thread.0].pid);
        crate::kdm::release_all(pid, false);
        RUN.with(|s| core::mem::replace(&mut s.slots[thread.0], Task::empty()).status)
    })
}

pub fn park(key: usize) {
    assert!(
        !interrupts::are_enabled(),
        "wait check and park must be atomic"
    );
    RUN.with(|s| s.slots[s.current].state = State::Waiting(key));
    arch::reschedule();
}

pub fn wake(key: usize) {
    RUN.with(|s| {
        if let Some(task) = s.slots.iter_mut().find(|t| t.state == State::Waiting(key)) {
            task.state = State::Ready;
        }
    })
}

pub fn sleep(ns: u64) {
    interrupts::without_interrupts(|| {
        let deadline = time::now_ns().saturating_add(ns);
        RUN.with(|s| s.slots[s.current].state = State::Sleep(deadline));
        arch::reschedule()
    })
}

pub fn verify() {
    use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
    static PHASE: AtomicU32 = AtomicU32::new(0);
    fn hog() {
        PHASE.store(1, SeqCst);
        let start = time::now_ns();
        // Deliberately avoid yield: only timer preemption can run the peer.
        while PHASE.load(SeqCst) == 1 {
            assert!(time::now_ns() - start < 1_000_000_000, "missing preemption");
            core::hint::spin_loop()
        }
    }
    let (a, b) = interrupts::without_interrupts(|| {
        (
            spawn(hog).unwrap(),
            spawn(|| {
                while PHASE.load(SeqCst) == 0 {
                    arch::reschedule()
                }
                assert_eq!(PHASE.swap(2, SeqCst), 1)
            })
            .unwrap(),
        )
    });
    join(a);
    join(b);
    let start = time::now_ns();
    sleep(15_000_000);
    assert!(time::now_ns() - start >= 15_000_000);
    log!(
        "INFO",
        "threads: timer preemption, sleep, join and guarded stacks OK"
    );
}
