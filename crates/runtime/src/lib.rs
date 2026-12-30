#![no_std]
#[cfg(feature = "client")]
pub mod client;
use kazuos_abi::*;

pub fn call(mut n: u64, a: u64, b: u64) -> (u64, u64, u64) {
    let (x, y);
    // Register-only INT 80; OPEN is the only operation borrowing user bytes.
    unsafe {
        core::arch::asm!("int 0x80",inout("rax")n,in("rdi")a,in("rsi")b,out("rdx")x,out("rcx")y)
    }
    (n, x, y)
}
pub fn exit(n: u64) -> ! {
    // The kernel removes this task before the interrupt returns.
    unsafe { core::arch::asm!("int 0x80","ud2",in("rax")EXIT,in("rdi")n,options(noreturn)) }
}
#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(101)
}

pub fn send(pid: u64, msg: u64) {
    assert_eq!(call(SEND, pid, msg).0, 0)
}
pub fn receive() -> Option<(u64, u64)> {
    let (r, pid, msg) = call(RECEIVE, 0, 0);
    if r == AGAIN {
        return None;
    }
    assert_eq!(r, 0);
    Some((pid, msg))
}
pub fn grant(i: usize, writable: bool) -> *mut u32 {
    assert_eq!(
        call(BUFFER, i as u64, 0),
        (0, SURFACE_PAGES * 4096, writable as u64)
    );
    (SHARED_BASE + i as u64 * SLOT_SIZE) as *mut u32
}
