use crate::{
    arch::{
        interrupts,
        paging::{
            RO, RW, RX, Tables,
            user::{BASE, END, Space, heap_pages},
        },
    },
    memory::Frames,
    scheduler,
};
use kazuos_boot_protocol::{BootInfo, EXEC, PAGE, WRITE};
use kazuos_image_format::{KDM_MAGIC, KXE_MAGIC, archive, elf::Image, strip_header};

const STACK: u64 = 16 * PAGE;
struct Process {
    thread: scheduler::Thread,
    space: Space,
}
impl Process {
    fn start(space: Space, entry: u64, pid: u64) -> Self {
        // This object retains all pages until the task has left its CR3.
        let image = if pid == DESKTOP {
            DESKTOP_IMAGE
        } else if pid == kazuos_abi::RTC_PID {
            kazuos_abi::RTC_IMAGE
        } else {
            INIT_IMAGE
        };
        let thread = unsafe { scheduler::spawn_user(space.root(), entry, END - 8, pid, image) }
            .expect("thread slots");
        Self { thread, space }
    }
    fn wait(self, frames: &mut Frames) -> u64 {
        let code = scheduler::join(self.thread);
        self.space.release(frames);
        code
    }
}

fn load(
    kernel: &Tables,
    frames: &mut Frames,
    image: &Image,
    elf: &[u8],
) -> Result<Space, &'static str> {
    let mut space = Space::new(kernel, frames)?;
    let mut populate = || {
        for (index, seg) in image.segments[..image.count].iter().enumerate() {
            let rights = if seg.flags & EXEC != 0 {
                RX
            } else if seg.flags & WRITE != 0 {
                RW
            } else {
                RO
            };
            let src = image.segment(index, elf).ok_or("segment outside ELF")?;
            for off in (0..seg.bytes).step_by(PAGE as usize) {
                let start = (off as usize).min(src.len());
                let end = (start + PAGE as usize).min(src.len());
                space.page(frames, BASE + seg.offset + off, rights, &src[start..end])?;
            }
        }
        for v in (END - STACK..END).step_by(PAGE as usize) {
            space.page(frames, v, RW, &[])?
        }
        Ok(())
    };
    if let Err(e) = populate() {
        space.release(frames);
        return Err(e);
    }
    Ok(space)
}

mod manager;
use crate::{bsp::Cell, sync::Semaphore};
use kazuos_abi::{DESKTOP, DESKTOP_IMAGE, INIT_IMAGE, INIT_PID};
pub use manager::{desktop_exited, request};

static STARTED: Cell<bool> = Cell::new(false);
static SESSION_REQUEST: Semaphore = Semaphore::new(0);
static SESSION_END: Semaphore = Semaphore::new(0);

pub fn start_session() -> u64 {
    if STARTED.with(|state| core::mem::replace(state, true)) {
        return kazuos_abi::DENIED;
    }
    SESSION_REQUEST.signal();
    SESSION_END.wait();
    0
}
pub fn init_exited() {
    if !STARTED.with(|v| *v) {
        SESSION_REQUEST.signal()
    }
}

pub struct Init {
    process: Process,
    before: (u64, u64),
}
impl Init {
    pub fn desktop(self, info: &BootInfo, kernel: &Tables, frames: &mut Frames) {
        let session_pages = manager::desktop(info, kernel, frames);
        SESSION_END.signal();
        assert_eq!(self.process.wait(frames), 0, "init failed");
        // Kernel stacks and heap growth stay mapped for init, its probe peer, the desktop
        // and every client thread spawned in the session. The session
        // figure already includes its stack page tables.
        let (free, used) = frames.stats();
        let fault = if cfg!(feature = "fault") { 1 } else { 0 };
        let permanent = (session_pages + (2 + fault) * 16) * PAGE;
        assert_eq!(
            (free + permanent, used - permanent),
            self.before,
            "init memory leak"
        );
        log!("INFO", "init: session ended, PID 1 reaped");
    }
}

fn archive_bytes(info: &BootInfo) -> &'static [u8] {
    let r = info.initramfs;
    // The validated LoaderData archive is pinned and mapped read-only.
    unsafe { core::slice::from_raw_parts(r.start as *const u8, r.bytes as usize) }
}
// Extract one program and verify its KXE/KDM header, returning
// the ELF behind it. A magic or version mismatch is a broken
// image, exactly like a missing file.
fn binary<'a>(info: &'a BootInfo, path: &str, magic: [u8; 4]) -> &'a [u8] {
    let file =
        archive::executable(archive_bytes(info), path).expect("invalid newc or missing executable");
    strip_header(file, magic).expect("executable header mismatch")
}

pub fn run(info: &BootInfo, kernel: &Tables, frames: &mut Frames) -> Init {
    crate::fs::init(archive_bytes(info));
    let before = frames.stats();
    let elf = binary(info, "bin/init.kxe", KXE_MAGIC);
    let image = Image::parse_at(elf, BASE, END - BASE - STACK - PAGE).expect("invalid init ELF");
    let mut left = load(kernel, frames, &image, elf).expect("load sender");
    let mut right = load(kernel, frames, &image, elf).expect("load responder");
    assert_ne!(left.root(), right.root());
    left.share(&mut right, frames, 0, 1)
        .expect("initial shared grant");
    log!(
        "INFO",
        "initramfs: bin/init.kxe ELF {} bytes, entry {:#x}",
        elf.len(),
        image.entry
    );
    let (mut init, probe) = interrupts::without_interrupts(|| {
        let init = Process::start(left, image.entry, INIT_PID);
        (init, Process::start(right, image.entry, 2))
    });
    SESSION_REQUEST.wait();
    assert!(STARTED.with(|v| *v), "init exited before session request");
    // PID 1 has finished the bootstrap exchange and is parked in START_SESSION.
    init.space.revoke_grant(frames, 0);
    scheduler::describe(&init.thread, None, INIT_IMAGE, init.space.owned_bytes());
    assert_eq!(probe.wait(frames), 42, "init IPC round trip");
    #[cfg(feature = "fault")]
    crate::tests::user_protection(kernel, frames);
    log!(
        "INFO",
        "Ring 3: private CR3/BSS, IPC 42 -> 43, PID 1 init waiting for desktop"
    );
    Init {
        process: init,
        before,
    }
}
