#![no_std]
#![no_main]
#![feature(alloc_error_handler)]
extern crate alloc;
#[macro_use]
mod debug;
mod arch;
mod boot;
mod bsp;
mod device;
mod devices;
mod fs;
mod hal;
mod input;
mod interrupt;
mod ipc;
mod kdm;
mod memory;
mod process;
mod scheduler;
mod sync;
mod syscall;
#[cfg(feature = "selftest")]
mod tests;
mod time;
use kazuos_boot_protocol::BootInfo;

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(info: &'static BootInfo) -> ! {
    hal::serial::init();
    boot::validate(info);
    boot::set_cmdline(info);
    debug::init(&info.framebuffer);
    log!(
        "INFO",
        "KazuOS x86_64 | UEFI ABI {} | GOP {}x{} | {} regions",
        info.version,
        info.framebuffer.width,
        info.framebuffer.height,
        info.region_count
    );
    {
        let (buf, len) = boot::cmdline();
        let text = core::str::from_utf8(&buf[..len]).unwrap_or("");
        log!(
            "INFO",
            "cmdline: {}",
            if text.is_empty() { "(empty)" } else { text }
        );
    }
    debug::phase(1);
    arch::identify();
    // One-time BSP installation with interrupts masked.
    unsafe { arch::install(info.stack.end().unwrap()) };
    log!("INFO", "GDT TSS IDT installed");
    debug::phase(2);
    // The loader has relinquished RAM, and the BSP is the only allocator.
    let mut frames = unsafe { memory::Frames::new(info) };
    frames.verify(info);
    debug::phase(3);
    let mut tables = memory::virtual_memory::init(info, &mut frames);
    memory::virtual_memory::verify(&mut tables, &mut frames);
    debug::phase(4);
    memory::heap::init(&mut tables, &mut frames);
    memory::heap::verify();
    debug::phase(5);
    let platform = hal::acpi::discover(info);
    log!("INFO", "ACPI: {platform:?}");
    hal::apic::init(&platform, &mut tables, &mut frames);
    hal::timer::start(&platform);
    arch::interrupts::enable();
    hal::timer::verify(&platform);
    debug::phase(6);
    scheduler::init(&mut tables, &mut frames);
    scheduler::verify();
    #[cfg(feature = "selftest")]
    memory::heap::verify_growth();
    debug::phase(7);
    sync::verify();
    debug::phase(8);
    let init = process::run(info, &tables, &mut frames);
    debug::phase(9);
    match arch::interrupts::without_interrupts(|| hal::ps2::init(&platform)) {
        Ok(()) => log!("INFO", "PS/2: keyboard and mouse IRQs enabled"),
        Err(e) => log!("WARN", "PS/2 unavailable: {e}"),
    }
    debug::phase(10);
    #[cfg(feature = "selftest")]
    tests::check_gop(info);
    init.desktop(info, &tables, &mut frames);
    #[cfg(feature = "selftest")]
    tests::finish();
    #[cfg(not(feature = "selftest"))]
    {
        panic!("desktop exited")
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch::interrupts::disable();
    log!("ERROR", "panic during {}: {info}", debug::stage());
    let (rip, rsp, flags) = arch::context();
    debug::panic_screen(debug::stage(), info, rip, rsp, flags);
    #[cfg(feature = "selftest")]
    tests::exit(false);
    #[cfg(not(feature = "selftest"))]
    arch::halt()
}
