use core::arch::global_asm;
use x86_64::{
    VirtAddr,
    instructions::{
        segmentation::{CS, DS, ES, SS, Segment},
        tables::{lidt, load_tss},
    },
    registers::control::Cr2,
    registers::model_specific::Msr,
    structures::{
        DescriptorTablePointer,
        gdt::{Descriptor, GlobalDescriptorTable},
        idt::{Entry, HandlerFunc},
        tss::TaskStateSegment,
    },
};

static mut GDT: GlobalDescriptorTable = GlobalDescriptorTable::new();
static mut TSS: TaskStateSegment = TaskStateSegment::new();
static mut IDT: [Entry<HandlerFunc>; 256] = [const { Entry::missing() }; 256];
static mut DOUBLE_STACK: [u128; 2048] = [0; 2048];

unsafe extern "C" {
    static vectors: [u64; 256];
}
global_asm!(include_str!("vectors.S"),dispatch=sym dispatch);

/// Called once on the BSP before interrupts. The tables remain live forever.
pub unsafe fn install(stack: u64) {
    // Long mode hardware aligns the interrupted stack to 16 bytes.
    // Save x87/SSE on every trap, with AVX disabled (no XSAVE context yet).
    unsafe {
        core::arch::asm!("mov rax, cr0","and rax, -13","mov cr0,rax",
            "mov rax,cr4","or rax,0x600","and rax,-327681","mov cr4,rax",out("rax") _);
        // Never expose a firmware syscall entry to ring 3. KazuOS uses only INT 80.
        let mut efer = Msr::new(0xc000_0080);
        efer.write(efer.read() & !1);
        if core::arch::x86_64::__cpuid(1).edx & (1 << 11) != 0 {
            Msr::new(0x174).write(0)
        }
        let tss = (&raw mut TSS).as_mut().unwrap();
        tss.privilege_stack_table[0] = VirtAddr::new(stack);
        tss.interrupt_stack_table[0] = VirtAddr::new((&raw mut DOUBLE_STACK).add(1) as u64);
        let gdt = (&raw mut GDT).as_mut().unwrap();
        let code = gdt.append(Descriptor::kernel_code_segment());
        let data = gdt.append(Descriptor::kernel_data_segment());
        let task = gdt.append(Descriptor::tss_segment_unchecked(tss));
        assert_eq!(gdt.append(Descriptor::user_data_segment()).0, 0x2b);
        assert_eq!(gdt.append(Descriptor::user_code_segment()).0, 0x33);
        gdt.load();
        CS::set_reg(code);
        SS::set_reg(data);
        DS::set_reg(data);
        ES::set_reg(data);
        // No TLS yet. Do not inherit firmware FS/GS state across the privilege boundary.
        core::arch::asm!("xor eax,eax","mov fs,ax","mov gs,ax",out("eax") _);
        Msr::new(0xc000_0100).write(0);
        Msr::new(0xc000_0101).write(0);
        load_tss(task);
        let idt = (&raw mut IDT).as_mut().unwrap();
        for (index, (gate, &addr)) in idt.iter_mut().zip(vectors.iter()).enumerate() {
            let options = gate.set_handler_addr(VirtAddr::new(addr));
            if index == 0x80 {
                options.set_privilege_level(x86_64::PrivilegeLevel::Ring3);
            }
            if index == 8 {
                options.set_stack_index(0);
            }
        }
        lidt(&DescriptorTablePointer {
            limit: (size_of_val(idt) - 1) as u16,
            base: VirtAddr::from_ptr(idt),
        });
    }
}

// Matches vectors.S, including the synthesized error slot and the CPU frame.
#[repr(C)]
pub struct Frame {
    regs: [u64; 15],
    vector: u64,
    error: u64,
    rip: u64,
    cs: u64,
    flags: u64,
    rsp: u64,
    ss: u64,
}
/// The caller exclusively owns a mapped, aligned, inactive kernel stack.
pub unsafe fn initial(top: u64, entry: fn()) -> u64 {
    let frame = Frame {
        regs: [0; 15],
        vector: 0,
        error: 0,
        rip: entry as usize as u64,
        cs: 8,
        flags: 0x202,
        rsp: top - 8,
        ss: 16,
    };
    unsafe { write_frame(top, frame) }
}
/// The caller owns a fresh kernel stack and a validated user entry and stack.
pub unsafe fn user_frame(top: u64, entry: u64, stack: u64, pid: u64) -> u64 {
    let mut frame = Frame {
        regs: [0; 15],
        vector: 0,
        error: 0,
        rip: entry,
        cs: 0x33,
        flags: 0x202,
        rsp: stack,
        ss: 0x2b,
    };
    frame.regs[5] = pid;
    unsafe { write_frame(top, frame) }
}

/// Must run on the BSP with interrupts masked, using a live slot's kernel stack.
pub unsafe fn kernel_stack(top: u64) {
    // TSS is packed. The descriptor retains only a raw address.
    unsafe {
        (&raw mut TSS.privilege_stack_table)
            .cast::<u64>()
            .write_unaligned(top)
    }
}

unsafe fn write_frame(top: u64, frame: Frame) -> u64 {
    let saved = top - 16 - size_of::<Frame>() as u64;
    let fx = (saved - 512) as *mut u8;
    // Clean x87 and SSE state, with architectural reset control values.
    unsafe {
        fx.write_bytes(0, 512);
        fx.cast::<u16>().write(0x37f);
        fx.add(24).cast::<u32>().write(0x1f80);
        (saved as *mut Frame).write(frame);
    }
    saved
}

pub fn reschedule() {
    // DPL 0 software interrupt, synchronous and not acknowledged to the APIC.
    unsafe { core::arch::asm!("int 0x20") }
}
// Charge the kernel slice that just ended and note what the
// resumed frame runs as, for CPU accounting. The saved pointer
// names a live frame on a kernel stack, written by the trap entry
// or by initial()/user_frame().
fn resume(saved: u64) -> u64 {
    let user = unsafe { (*(saved as *const Frame)).cs & 3 == 3 };
    crate::scheduler::leave_kernel(user);
    saved
}
extern "sysv64" fn dispatch(f: &mut Frame) -> u64 {
    let saved = core::ptr::from_mut(f) as u64;
    crate::scheduler::enter_kernel();
    if f.vector == 0x80 && f.cs & 3 == 3 {
        let (result, from, value, switch) =
            crate::syscall::dispatch(f.regs[0], f.regs[5], f.regs[4], f.regs[3]);
        f.regs[0] = result;
        f.regs[3] = from;
        f.regs[2] = value;
        let out = if switch {
            crate::scheduler::schedule(saved)
        } else {
            saved
        };
        return resume(out);
    }
    if f.vector == 32 || (f.vector >= 48 && crate::interrupt::handle(f.vector as u8)) {
        return resume(crate::scheduler::schedule(saved));
    }
    if f.cs & 3 == 3 && matches!(f.vector,0|1|3..=7|10..=14|16|17|19|21) {
        log!(
            "ERROR",
            "user exception {} RIP={:#x} error={:#x} CR2={:#x}",
            f.vector,
            f.rip,
            f.error,
            Cr2::read_raw()
        );
        #[cfg(feature = "fault")]
        crate::tests::observe_user_fault(f.vector, f.error, f.rip, Cr2::read_raw());
        crate::scheduler::terminate(u64::MAX);
        return resume(crate::scheduler::schedule(saved));
    }
    let name = match f.vector {
        0 => "divide",
        1 => "debug",
        2 => "NMI",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bound",
        6 => "invalid opcode",
        7 => "device unavailable",
        8 => "double fault",
        10 => "invalid TSS",
        11 => "segment absent",
        12 => "stack fault",
        13 => "general protection",
        14 => "page fault",
        16 => "x87",
        17 => "alignment",
        18 => "machine check",
        19 => "SIMD",
        20 => "virtualization",
        21 => "control protection",
        _ => "unexpected vector",
    };
    log!(
        "ERROR",
        "{} vector={} error={:#x} phase={}",
        name,
        f.vector,
        f.error,
        crate::debug::stage()
    );
    log!(
        "ERROR",
        "RIP={:#x} RSP={:#x} RFLAGS={:#x} CS={:#x} SS={:#x}",
        f.rip,
        f.rsp,
        f.flags,
        f.cs,
        f.ss
    );
    if f.vector == 14 {
        log!(
            "ERROR",
            "CR2={:#x} present={} write={} user={} reserved={} fetch={}",
            Cr2::read_raw(),
            f.error & 1 != 0,
            f.error & 2 != 0,
            f.error & 4 != 0,
            f.error & 8 != 0,
            f.error & 16 != 0
        );
    }
    for (name, regs) in [
        "rax rbx rcx",
        "rdx rsi rdi",
        "rbp r8 r9",
        "r10 r11 r12",
        "r13 r14 r15",
    ]
    .iter()
    .zip(f.regs.chunks(3))
    {
        log!(
            "ERROR",
            "{}: {:016x} {:016x} {:016x}",
            name,
            regs[0],
            regs[1],
            regs[2]
        );
    }
    #[cfg(feature = "fault")]
    if f.vector == 14
        && f.error == 3
        && Cr2::read_raw() == kazuos_boot_protocol::BASE
        && crate::tests::expected(f.rip)
    {
        crate::debug::print(format_args!("KAZUOS PASS write-protect\n"));
        crate::tests::exit(true)
    }
    #[cfg(feature = "selftest")]
    crate::tests::exit(false);
    #[cfg(not(feature = "selftest"))]
    super::halt()
}
