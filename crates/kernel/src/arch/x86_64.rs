pub mod paging;
mod traps;
pub use ::x86_64::instructions::{hlt, interrupts, port::Port};
use core::arch::{asm, x86_64::__cpuid};
pub use traps::{initial, install, kernel_stack, reschedule, user_frame};

pub fn apic_base() -> u64 {
    use ::x86_64::registers::model_specific::Msr;
    assert_ne!(__cpuid(1).edx & 512, 0, "local APIC required");
    // CPUID advertises IA32_APIC_BASE. Require firmware-enabled xAPIC mode.
    let value = unsafe { Msr::new(0x1b).read() };
    assert_eq!(value & 0xc00, 0x800, "xAPIC mode required");
    value & 0x000f_ffff_ffff_f000
}

pub fn identify() {
    let l = __cpuid(0);
    let mut vendor = [0; 12];
    for (chunk, reg) in vendor.chunks_mut(4).zip([l.ebx, l.edx, l.ecx]) {
        chunk.copy_from_slice(&reg.to_le_bytes());
    }
    let features = __cpuid(1);
    let ext = __cpuid(0x80000001);
    assert_ne!(ext.edx & (1 << 20), 0, "NX required");
    if features.edx & (1 << 16) != 0 {
        // The device PTEs use PAT entry 3 (PWT + PCD). Do not alias MMIO as WB.
        let pat = unsafe { ::x86_64::registers::model_specific::Msr::new(0x277).read() };
        assert_eq!((pat >> 24) & 0xff, 0, "PAT[3] must be UC");
        assert_eq!(pat & 0xff, 6, "PAT[0] must be WB");
    }
    log!(
        "INFO",
        "CPU {} signature={:#x} APIC={} TSC={} NX={} x2APIC={}",
        core::str::from_utf8(&vendor).unwrap_or("?"),
        features.eax,
        features.edx & 512 != 0,
        features.edx & 16 != 0,
        ext.edx & (1 << 20) != 0,
        features.ecx & (1 << 21) != 0
    );
}

pub fn context() -> (u64, u64, u64) {
    let (rsp, rip, flags): (u64, u64, u64);
    // Sample the diagnostic context without modifying register flags.
    unsafe {
        asm!("mov {}, rsp","lea {}, [rip]","pushfq","pop {}",out(reg)rsp,out(reg)rip,out(reg)flags,options(preserves_flags))
    }
    log!(
        "ERROR",
        "diagnostic RIP={rip:#x} RSP={rsp:#x} RFLAGS={flags:#x}"
    );
    (rip, rsp, flags)
}

pub fn halt() -> ! {
    interrupts::disable();
    loop {
        hlt()
    }
}
