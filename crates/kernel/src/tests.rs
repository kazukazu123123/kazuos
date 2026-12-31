use crate::{arch, debug};
use kazuos_boot_protocol::BootInfo;

pub fn exit(success: bool) -> ! {
    arch::interrupts::disable();
    // Only the dedicated test machine exposes isa-debug-exit.
    unsafe { arch::Port::<u32>::new(0xf4).write(if success { 0x10 } else { 0x11 }) }
    arch::halt()
}

#[cfg(feature = "fault")]
core::arch::global_asm!(
    ".global test_write",
    "test_write:",
    "mov byte ptr [rdi], 0",
    "ud2"
);
#[cfg(feature = "fault")]
unsafe extern "sysv64" {
    fn test_write(addr: u64) -> !;
}
#[cfg(feature = "fault")]
pub fn expected(ip: u64) -> bool {
    ip == test_write as *const () as u64
}

#[cfg(feature = "fault")]
static USER_FAULT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "fault")]
pub fn observe_user_fault(vector: u64, error: u64, rip: u64, cr2: u64) {
    assert_eq!(
        (vector, error, rip, cr2),
        (14, 5, arch::paging::user::BASE, kazuos_boot_protocol::BASE)
    );
    USER_FAULT.store(true, core::sync::atomic::Ordering::Relaxed);
}

#[cfg(feature = "fault")]
pub fn user_protection(pt: &arch::paging::Tables, frames: &mut crate::memory::Frames) {
    use arch::paging::{
        RW, RX,
        user::{BASE, END, Space},
    };
    let mut space = Space::new(pt, frames).unwrap();
    // Single supervisor read probe (MOV RAX, moffs64); UD2 cannot pass this test.
    let mut code = [0x48, 0xa1, 0, 0, 0, 0, 0, 0, 0, 0, 0x0f, 0x0b];
    code[2..10].copy_from_slice(&kazuos_boot_protocol::BASE.to_le_bytes());
    space.page(frames, BASE, RX, &code).unwrap();
    space
        .page(frames, END - kazuos_boot_protocol::PAGE, RW, &[])
        .unwrap();
    // Retain the private address space until the faulted thread is reaped.
    let t = unsafe {
        crate::scheduler::spawn_user(space.root(), BASE, END - 8, 3, kazuos_abi::INIT_IMAGE)
    }
    .unwrap();
    assert_eq!(crate::scheduler::join(t), u64::MAX);
    assert!(USER_FAULT.load(core::sync::atomic::Ordering::Relaxed));
    space.release(frames);
    log!("INFO", "Ring 3 supervisor read rejected; kernel resumed");
}

pub fn check_gop(info: &BootInfo) {
    // Check actual GOP readback of the first '[' glyph, not just mode metadata.
    let f = info.framebuffer;
    let mut ink = false;
    for y in 0..16 {
        for x in 0..8 {
            // The validated first cell fits the mapped framebuffer.
            let value = unsafe {
                (f.memory.start as *const u32)
                    .add(y * f.stride as usize + x)
                    .read_volatile()
            };
            ink |= value & 0xffffff
                == if f.format == kazuos_boot_protocol::RGB {
                    0xffe595
                } else {
                    0x95e5ff
                };
        }
    }
    assert!(ink, "GOP readback failed");
}

pub fn finish() -> ! {
    #[cfg(feature = "fault")]
    {
        debug::print(format_args!("Testing supervisor write to RX page\n"));
        // This VM can pass only via a precise fault on this instruction.
        unsafe { test_write(kazuos_boot_protocol::BASE) }
    }
    #[cfg(not(feature = "fault"))]
    {
        debug::print(format_args!("KAZUOS PASS boot\n"));
        exit(true)
    }
}
