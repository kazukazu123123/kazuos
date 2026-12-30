#![no_main]
#![no_std]
extern crate alloc;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kazuos_abi::*;

use kazuos_runtime::{call, exit};

static PRIVATE: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(id: u64) -> ! {
    assert_eq!(call(GET_PID, 0, 0).0, id);
    assert_eq!(PRIVATE.swap(id, SeqCst), 0);
    assert_eq!(call(999, 0, 0).0, UNKNOWN);
    assert_eq!(call(DISPLAY_MODE, 0, 0).0, DENIED);
    assert_eq!(
        call(DEVICE_OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    assert_eq!(call(IPC_SEND, 0, 0).0, NO_PROCESS);
    if id == 1 {
        // The peer only replies after the first ping. Exercise FIFO, overflow and empty.
        let capacity = IPC_CAPACITY as u64;
        for word in 0..capacity {
            assert_eq!(call(IPC_SEND, id, word).0, 0)
        }
        assert_eq!(call(IPC_SEND, id, capacity).0, AGAIN);
        for word in 0..capacity {
            assert_eq!(call(IPC_RECEIVE, 0, 0), (0, id, word))
        }
        assert_eq!(call(IPC_RECEIVE, 0, 0).0, AGAIN);
    }
    assert_eq!(
        call(SURFACE_INFO, 0, 0),
        (0, SHARED_BASE, (4096 << 1) | (id == 1) as u64)
    );
    assert_eq!(call(SURFACE_INFO, 1, 0).0, DENIED);
    // Dynamic heap pages: exact ranges only, zeroed on arrival, and a
    // Vec far larger than the static arena grows through MEM_ALLOC.
    assert_eq!(call(MEM_ALLOC, 0, 0).0, INVALID);
    assert_eq!(call(MEM_ALLOC, u64::MAX, 0).0, INVALID);
    let heap = call(MEM_ALLOC, 32, 0).0;
    assert!((HEAP_BASE..HEAP_END).contains(&heap));
    // The kernel mapped these pages RW for this process alone.
    unsafe {
        assert_eq!((heap as *const u64).read(), 0);
        (heap as *mut u64).write(0x4b415a55);
        ((heap + 32 * 4096 - 8) as *mut u64).write(0x4b415a55);
        assert_eq!(((heap + 32 * 4096 - 8) as *const u64).read(), 0x4b415a55);
    }
    assert_eq!(call(MEM_FREE, heap, 31).0, INVALID);
    assert_eq!(call(MEM_FREE, heap + 4096, 32).0, INVALID);
    assert_eq!(call(MEM_FREE, SHARED_BASE, 1).0, INVALID);
    assert_eq!(call(MEM_FREE, heap, 32).0, 0);
    assert_eq!(call(MEM_FREE, heap, 32).0, INVALID);
    let mut big = alloc::vec![0u8; 200_000];
    big[0] = 1;
    big[199_999] = 2;
    assert_eq!(big.iter().map(|&b| u64::from(b)).sum::<u64>(), 3);
    drop(big);
    // A single atomic word in the kernel-granted page, RW in PID 1 and RO in PID 2.
    let shared = unsafe { &*(SHARED_BASE as *const AtomicU64) };
    let peer = 3 - id;
    let start = call(MONOTONIC_NS, 0, 0).0;
    if id == 1 {
        assert_eq!(shared.load(SeqCst), 0);
        shared.store(0x4b415a55, SeqCst);
        assert_eq!(call(IPC_SEND, peer, 42).0, 0)
    }
    loop {
        let (status, from, value) = call(IPC_RECEIVE, 0, 0);
        if status == 0 {
            assert_eq!(from, peer);
            if id == 2 {
                assert_eq!(value, 42);
                assert_eq!(shared.load(SeqCst), 0x4b415a55);
                assert_eq!(call(IPC_SEND, peer, value + 1).0, 0);
            } else {
                assert_eq!(value, 43)
            }
            assert_eq!(PRIVATE.load(SeqCst), id);
            if id == INIT_PID {
                // Start the graphical session, then stay resident until it ends.
                assert_eq!(call(START_SESSION, 0, 0).0, 0);
                assert_eq!(call(SURFACE_INFO, 0, 0).0, DENIED);
                exit(0);
            }
            exit(value)
        }
        assert_eq!(status, AGAIN);
        assert!(call(MONOTONIC_NS, 0, 0).0 - start < 2_000_000_000);
        call(YIELD, 0, 0);
    }
}
