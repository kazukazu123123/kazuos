#![no_std]
#[cfg(feature = "client")]
pub mod client;
use kazuos_abi::*;

pub fn call(mut n: u64, a: u64, b: u64) -> (u64, u64, u64) {
    let (x, y);
    // Register-only INT 80; OPEN and LOG borrow bounded user bytes.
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
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Format into a fixed stack buffer. The heap may be the thing that
    // failed, so the panic path must not allocate.
    struct Buffer {
        bytes: [u8; 512],
        len: usize,
    }
    impl core::fmt::Write for Buffer {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let room = self.bytes.len() - self.len;
            let take = room.min(s.len());
            self.bytes[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
            self.len += take;
            Ok(())
        }
    }
    let mut buffer = Buffer {
        bytes: [0; 512],
        len: 0,
    };
    use core::fmt::Write as _;
    let _ = write!(buffer, "panic: {info}");
    call(LOG, buffer.bytes.as_ptr() as u64, buffer.len as u64);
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

// User processes are single-threaded, so a first-fit free list over a
// static heap is enough for the Vec-based window and process lists. The
// heap lives in BSS inside the private 2 MiB window; allocation failure
// aborts through the default alloc error handler.
#[cfg(not(test))]
mod heap {
    use core::alloc::{GlobalAlloc, Layout};
    use core::cell::UnsafeCell;

    const HEAP_BYTES: usize = 64 * 1024;
    #[repr(align(16))]
    struct Heap(UnsafeCell<[u8; HEAP_BYTES]>);
    // Single-threaded user processes never share this heap across threads.
    unsafe impl Sync for Heap {}
    static HEAP: Heap = Heap(UnsafeCell::new([0; HEAP_BYTES]));
    static mut HEAD: *mut Block = core::ptr::null_mut();

    struct Block {
        size: usize,
        next: *mut Block,
    }
    const HEADER: usize = 16;

    unsafe fn init() {
        unsafe {
            let start = HEAP.0.get() as *mut Block;
            (*start).size = HEAP_BYTES;
            (*start).next = core::ptr::null_mut();
            HEAD = start;
        }
    }

    pub struct Allocator;
    unsafe impl GlobalAlloc for Allocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            unsafe { alloc_inner(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { dealloc_inner(ptr, layout) }
        }
    }
    unsafe fn alloc_inner(layout: Layout) -> *mut u8 {
        unsafe {
            if HEAD.is_null() {
                init();
            }
            let need = (layout.size() + HEADER).next_multiple_of(16);
            let align = layout.align().max(16);
            let mut prev: *mut Block = core::ptr::null_mut();
            let mut cur = HEAD;
            while !cur.is_null() {
                let base = cur as usize;
                let payload = (base + HEADER).next_multiple_of(align);
                let used = payload - base + layout.size();
                if used <= (*cur).size {
                    let total = used.next_multiple_of(16);
                    if (*cur).size - total >= HEADER + 16 {
                        let rest = (base + total) as *mut Block;
                        (*rest).size = (*cur).size - total;
                        (*rest).next = (*cur).next;
                        if prev.is_null() {
                            HEAD = rest;
                        } else {
                            (*prev).next = rest;
                        }
                    } else if prev.is_null() {
                        HEAD = (*cur).next;
                    } else {
                        (*prev).next = (*cur).next;
                    }
                    // Record the block start just before the payload so
                    // dealloc can recover it regardless of alignment.
                    *((payload - 8) as *mut usize) = base;
                    *((payload - 16) as *mut usize) = total.max(need);
                    return payload as *mut u8;
                }
                prev = cur;
                cur = (*cur).next;
            }
            core::ptr::null_mut()
        }
    }
    unsafe fn dealloc_inner(ptr: *mut u8, _layout: Layout) {
        unsafe {
            let payload = ptr as usize;
            let base = *((payload - 8) as *const usize);
            let size = *((payload - 16) as *const usize);
            let block = base as *mut Block;
            (*block).size = size;
            // Insert in address order and coalesce with neighbours.
            let mut prev: *mut Block = core::ptr::null_mut();
            let mut cur = HEAD;
            while !cur.is_null() && (cur as usize) < base {
                prev = cur;
                cur = (*cur).next;
            }
            (*block).next = cur;
            if prev.is_null() {
                HEAD = block;
            } else {
                (*prev).next = block;
                if prev as usize + (*prev).size == base {
                    (*prev).size += (*block).size;
                    (*prev).next = (*block).next;
                    // The merged block may now touch the next one too.
                    let merged = prev;
                    let next = (*merged).next;
                    if !next.is_null() && merged as usize + (*merged).size == next as usize {
                        (*merged).size += (*next).size;
                        (*merged).next = (*next).next;
                    }
                    return;
                }
            }
            if !cur.is_null() && base + (*block).size == cur as usize {
                (*block).size += (*cur).size;
                (*block).next = (*cur).next;
            }
        }
    }
    #[global_allocator]
    static ALLOCATOR: Allocator = Allocator;
}
