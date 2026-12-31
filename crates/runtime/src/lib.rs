#![no_std]
#[cfg(feature = "client")]
pub mod client;
use kazuos_abi::*;

pub fn call(mut n: u64, a: u64, b: u64) -> (u64, u64, u64) {
    let (x, y);
    // Register-only INT 80; FILE_OPEN and LOG_WRITE borrow bounded user bytes.
    unsafe {
        core::arch::asm!("int 0x80",inout("rax")n,in("rdi")a,in("rsi")b,out("rdx")x,out("rcx")y)
    }
    (n, x, y)
}
pub fn call3(mut n: u64, a: u64, b: u64, c: u64) -> (u64, u64, u64) {
    let (x, y);
    unsafe {
        core::arch::asm!("int 0x80",inout("rax")n,in("rdi")a,in("rsi")b,inout("rdx")c=>x,out("rcx")y)
    }
    (n, x, y)
}
// Files: the read-only initramfs at the root, plus /dev devices.
// Writes go to device fds only; regular files return READ_ONLY.
// Errors are the sentinel codes from kazuos_abi.
pub fn file_open(path: &str) -> Result<u64, u64> {
    match call(FILE_OPEN, path.as_ptr() as u64, path.len() as u64).0 {
        fd if fd < 3 + MAX_FDS as u64 => Ok(fd),
        error => Err(error),
    }
}
pub fn file_read(fd: u64, buf: &mut [u8]) -> Result<usize, u64> {
    match call3(FILE_READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64).0 {
        n if n <= buf.len() as u64 => Ok(n as usize),
        error => Err(error),
    }
}
pub fn file_write(fd: u64, buf: &[u8]) -> Result<usize, u64> {
    match call3(FILE_WRITE, fd, buf.as_ptr() as u64, buf.len() as u64).0 {
        n if n <= buf.len() as u64 => Ok(n as usize),
        error => Err(error),
    }
}
// One control request on an fd. IOCTL_INFO returns the kind and
// size; device classes number their own requests above it.
pub fn file_ioctl(fd: u64, request: u64, arg: u64) -> Result<(u64, u64), u64> {
    let (r, x, y) = call3(FILE_IOCTL, fd, request, arg);
    if r == 0 { Ok((x, y)) } else { Err(r) }
}
pub fn file_close(fd: u64) -> Result<(), u64> {
    match call(FILE_CLOSE, fd, 0).0 {
        0 => Ok(()),
        error => Err(error),
    }
}
// One directory entry per call: name length, kind and size, or None
// at the end of the directory.
pub fn dir_read(fd: u64, buf: &mut [u8]) -> Result<Option<(usize, u64, u64)>, u64> {
    let (n, kind, size) = call3(DIR_READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64);
    match n {
        0 => Ok(None),
        n if n <= buf.len() as u64 => Ok(Some((n as usize, kind, size))),
        error => Err(error),
    }
}
pub fn file_info(fd: u64) -> Result<(u64, u64), u64> {
    let (r, kind, size) = call(FILE_INFO, fd, 0);
    if r == 0 { Ok((kind, size)) } else { Err(r) }
}
// KazuOS Driver Module: claim hardware from the kernel. Only
// driver images may claim; everyone else gets DENIED. An MMIO
// claim returns the user address the range was mapped at.
pub fn kdm_claim(kind: u64, base: u64, len: u64) -> Result<u64, u64> {
    let (r, va, _) = call3(KDM_CLAIM, kind, base, len);
    if r == 0 { Ok(va) } else { Err(r) }
}
pub fn kdm_release(kind: u64, base: u64, len: u64) -> Result<(), u64> {
    match call3(KDM_RELEASE, kind, base, len).0 {
        0 => Ok(()),
        error => Err(error),
    }
}
pub fn kdm_port_read(port: u64, width: u64) -> Result<u64, u64> {
    let (r, value, _) = call(KDM_PORT_READ, port, width);
    if r == 0 { Ok(value) } else { Err(r) }
}
pub fn kdm_port_write(port: u64, width: u64, value: u64) -> Result<(), u64> {
    match call3(KDM_PORT_WRITE, port, width, value).0 {
        0 => Ok(()),
        error => Err(error),
    }
}
// Wait for one interrupt on a claimed IRQ, up to timeout_ns.
// The kernel take is non-blocking; WAIT_EVENT sleeps between
// takes and a pending claimed IRQ wakes it.
pub fn kdm_irq_wait(irq: u64, timeout_ns: u64) -> Result<(), u64> {
    let start = call(MONOTONIC_NS, 0, 0).0;
    loop {
        match call(KDM_IRQ_WAIT, irq, 0).0 {
            0 => return Ok(()),
            AGAIN => {
                let elapsed = call(MONOTONIC_NS, 0, 0).0 - start;
                if elapsed >= timeout_ns {
                    return Err(AGAIN);
                }
                call(WAIT_EVENT, timeout_ns - elapsed, 0);
            }
            error => return Err(error),
        }
    }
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
    call(LOG_WRITE, buffer.bytes.as_ptr() as u64, buffer.len as u64);
    exit(101)
}

// Named IPC channels. The creator fd is the receiving end; an
// opened fd is a sending end. Both share the file descriptor
// table, so file_close closes them too.
pub fn ipc_create(name: &str) -> Result<u64, u64> {
    match call(IPC_CREATE, name.as_ptr() as u64, name.len() as u64).0 {
        fd if fd < 3 + MAX_FDS as u64 => Ok(fd),
        error => Err(error),
    }
}
pub fn ipc_open(name: &str) -> Result<u64, u64> {
    match call(IPC_OPEN, name.as_ptr() as u64, name.len() as u64).0 {
        fd if fd < 3 + MAX_FDS as u64 => Ok(fd),
        error => Err(error),
    }
}
pub fn ipc_send(fd: u64, msg: u64) -> Result<(), u64> {
    match call(IPC_SEND, fd, msg).0 {
        0 => Ok(()),
        error => Err(error),
    }
}
// The next message on a creator fd, with the sender PID and image
// the kernel attached. None when the queue is empty.
pub fn ipc_receive(fd: u64) -> Option<(u64, u64, u64)> {
    let (r, sender, msg) = call(IPC_RECEIVE, fd, 0);
    if r == AGAIN {
        return None;
    }
    assert_eq!(r, 0);
    Some((sender & 0xffff_ffff, sender >> 32, msg))
}
pub fn ipc_close(fd: u64) -> Result<(), u64> {
    match call(IPC_CLOSE, fd, 0).0 {
        0 => Ok(()),
        error => Err(error),
    }
}
// Map fresh private RW+NX pages in the dynamic heap region. The pages
// are zeroed by the kernel and reclaimed at exit even without MEM_FREE.
pub fn mem_alloc(pages: u64) -> Option<*mut u8> {
    let va = call(MEM_ALLOC, pages, 0).0;
    (HEAP_BASE..HEAP_END).contains(&va).then_some(va as *mut u8)
}
pub fn mem_free(ptr: *mut u8, pages: u64) -> bool {
    call(MEM_FREE, ptr as u64, pages).0 == 0
}

// Resolve a surface grant to its address. ID 0 is the caller's own
// writable surface; a window ID names a grant in the caller's space,
// which for the compositor is the read-only view of a client surface.
pub fn grant(id: u64, writable: bool) -> *mut u32 {
    let (status, va, packed) = call(SURFACE_INFO, id, 0);
    assert_eq!(status, 0);
    // The byte count varies with the window size; it only grows.
    assert_eq!(packed & 1, writable as u64);
    let bytes = packed >> 1;
    assert!(bytes > 0 && bytes % 4096 == 0 && bytes <= SURFACE_MAX_PAGES * 4096);
    assert!((SHARED_BASE..SHARED_END).contains(&va));
    va as *mut u32
}

// User processes are single-threaded, so a first-fit free list is
// enough for the Vec-based window and process lists. The heap starts in
// a static BSS arena inside the private 2 MiB window and grows through
// MEM_ALLOC when that runs out, so the window count is bounded by
// physical memory rather than the arena size. Grown regions stay mapped
// for reuse until exit, when the kernel reclaims them. Allocation
// failure aborts through the default alloc error handler.
#[cfg(not(test))]
mod heap {
    use core::alloc::{GlobalAlloc, Layout};
    use core::cell::UnsafeCell;

    const HEAP_BYTES: usize = 64 * 1024;
    // Growth chunk: 64 pages, 256 KiB. Large allocations request exactly
    // the pages they need instead.
    const GROW_PAGES: usize = 64;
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
            loop {
                if let Some(ptr) = take_block(layout) {
                    return ptr;
                }
                if !grow(layout) {
                    return core::ptr::null_mut();
                }
            }
        }
    }
    // First fit over the free list. Returns None when no block fits.
    unsafe fn take_block(layout: Layout) -> Option<*mut u8> {
        unsafe {
            let align = layout.align().max(16);
            let mut prev: *mut Block = core::ptr::null_mut();
            let mut cur = HEAD;
            while !cur.is_null() {
                let base = cur as usize;
                let payload = (base + HEADER).next_multiple_of(align);
                let used = payload - base + layout.size();
                if used <= (*cur).size {
                    let total = used.next_multiple_of(16);
                    // The recorded size is the exact span taken from the
                    // free list, so dealloc can coalesce precisely.
                    let taken = if (*cur).size - total >= HEADER + 16 {
                        let rest = (base + total) as *mut Block;
                        (*rest).size = (*cur).size - total;
                        (*rest).next = (*cur).next;
                        if prev.is_null() {
                            HEAD = rest;
                        } else {
                            (*prev).next = rest;
                        }
                        total
                    } else {
                        if prev.is_null() {
                            HEAD = (*cur).next;
                        } else {
                            (*prev).next = (*cur).next;
                        }
                        (*cur).size
                    };
                    // Record the block start just before the payload so
                    // dealloc can recover it regardless of alignment.
                    *((payload - 8) as *mut usize) = base;
                    *((payload - 16) as *mut usize) = taken;
                    return Some(payload as *mut u8);
                }
                prev = cur;
                cur = (*cur).next;
            }
            None
        }
    }
    // Ask the kernel for more pages and add them as one free block. The
    // region stays mapped for reuse; exit reclaims it.
    unsafe fn grow(layout: Layout) -> bool {
        let Some(bytes) = layout.size().checked_add(HEADER + layout.align().max(16)) else {
            return false;
        };
        let pages = GROW_PAGES.max(bytes.div_ceil(4096));
        match super::mem_alloc(pages as u64) {
            Some(ptr) => {
                unsafe { insert_free(ptr as usize, pages * 4096) }
                true
            }
            None => false,
        }
    }
    unsafe fn dealloc_inner(ptr: *mut u8, _layout: Layout) {
        unsafe {
            let payload = ptr as usize;
            let base = *((payload - 8) as *const usize);
            let size = *((payload - 16) as *const usize);
            insert_free(base, size);
        }
    }
    // Insert a free span in address order and coalesce with neighbours.
    unsafe fn insert_free(base: usize, size: usize) {
        unsafe {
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
