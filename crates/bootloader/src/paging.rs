use core::arch::{asm, x86_64::__cpuid};
use kazuos_boot_protocol::*;

pub fn supported() -> bool {
    let cr4: u64;
    // UEFI x64 executes at CPL0. Five-level tables need a different handoff.
    unsafe { asm!("mov {}, cr4",out(reg)cr4,options(nostack,nomem)) }
    cr4 & (1 << 12) == 0
        && __cpuid(0x80000000).eax >= 0x80000001
        && __cpuid(0x80000001).edx & (1 << 20) != 0
}

// The loader owns these zeroed pages. Preserve firmware identity mappings
// in the low half only until the kernel can build its own complete tree.
pub unsafe fn enter(info: &BootInfo, entry: u64) -> ! {
    let root = info.tables.start;
    let pdpt = root + PAGE;
    let pd = pdpt + PAGE;
    let cr3: u64;
    unsafe {
        asm!("cli","cld","mov {}, cr3",out(reg)cr3,options(nostack));
        core::ptr::copy_nonoverlapping(
            (cr3 & 0x000f_ffff_ffff_f000) as *const u64,
            root as *mut u64,
            256,
        );
        (root as *mut u64).add(511).write(pdpt | 3);
        (pdpt as *mut u64).add(510).write(pd | 3);
        for seg in &info.segments[..info.segment_count as usize] {
            let flags =
                1 | (seg.flags & WRITE) as u64 | if seg.flags & EXEC == 0 { 1 << 63 } else { 0 };
            for offset in (seg.offset..seg.offset + seg.bytes).step_by(PAGE as usize) {
                let i = offset / PAGE;
                let table = pd + PAGE + (i / 512) * PAGE;
                (pd as *mut u64).add((i / 512) as usize).write(table | 3);
                (table as *mut u64)
                    .add((i % 512) as usize)
                    .write((info.kernel.start + offset) | flags);
            }
        }
        // Enable NX and supervisor write protection. Drop stale global TLB entries.
        asm!(
            "rdmsr","or eax, 0x800","wrmsr",
            "mov rax, cr0","or rax, 0x10000","mov cr0, rax",
            "mov rax, cr4","and rax, -129","mov cr4, rax",
            "mov cr3, r8","mov rsp, r9","xor ebp, ebp","call r10","ud2",
            in("ecx")0xc0000080u32,in("r8")root,in("r9")info.stack.start+info.stack.bytes,
            in("r10")entry,in("rdi")info,options(noreturn)
        )
    }
}
