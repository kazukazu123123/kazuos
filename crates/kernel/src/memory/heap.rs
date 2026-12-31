use super::Frames;
use crate::arch::paging::{RW, Tables};
use alloc::{boxed::Box, vec::Vec};
use core::alloc::{GlobalAlloc, Layout};
use kazuos_boot_protocol::PAGE;
use linked_list_allocator::LockedHeap;

const START: u64 = 0xffff_a000_0000_0000;
const SIZE: usize = 2 * 1024 * 1024;

static HEAP: LockedHeap = LockedHeap::empty();
struct PreemptSafe;
#[global_allocator]
static ALLOCATOR: PreemptSafe = PreemptSafe;
// The BSP must never preempt a heap lock holder. Forward GlobalAlloc contracts unchanged.
unsafe impl GlobalAlloc for PreemptSafe {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        crate::arch::interrupts::without_interrupts(|| unsafe { HEAP.alloc(l) })
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        crate::arch::interrupts::without_interrupts(|| unsafe { HEAP.dealloc(p, l) })
    }
}

pub fn init(pt: &mut Tables, frames: &mut Frames) {
    for offset in (0..SIZE).step_by(PAGE as usize) {
        let p = frames.pin();
        // Dedicated heap pages, not reachable by the frame free path.
        unsafe { pt.map(frames, START + offset as u64, p, RW, false) }
    }
    // The entire range is writable and exclusively owned by GlobalAlloc.
    unsafe { HEAP.lock().init(START as *mut u8, SIZE) }
}
pub fn used() -> usize {
    crate::arch::interrupts::without_interrupts(|| HEAP.lock().used())
}
pub fn free() -> usize {
    SIZE - used()
}

pub fn verify() {
    #[repr(align(4096))]
    struct Aligned(u64);
    let before = used();
    {
        let data = Box::new(Aligned(0xfeed));
        assert_eq!(core::ptr::from_ref(&*data) as usize % 4096, 0);
        let list: Vec<_> = (0..256).map(|i| data.0 + i).collect();
        assert_eq!(list[255], 0xffec);
        assert!(used() > before);
    }
    assert_eq!(used(), before);
    let too_large = Layout::from_size_align(SIZE + PAGE as usize, 16).unwrap();
    // A valid layout exceeding total capacity must be rejected without panicking.
    assert!(unsafe { HEAP.alloc(too_large) }.is_null());
    log!(
        "INFO",
        "heap alloc/free/align/OOM OK; used={}/{} bytes",
        used(),
        SIZE
    );
}

#[alloc_error_handler]
fn oom(layout: Layout) -> ! {
    panic!("heap exhausted: {layout:?}")
}
