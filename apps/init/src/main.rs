#![no_main]
#![no_std]
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kazuos_abi::*;

use kazuos_runtime::{call, exit};

static PRIVATE: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(id: u64) -> ! {
    assert_eq!(call(PID, 0, 0).0, id);
    assert_eq!(PRIVATE.swap(id, SeqCst), 0);
    assert_eq!(call(999, 0, 0).0, UNKNOWN);
    assert_eq!(call(DISPLAY, 0, 0).0, DENIED);
    assert_eq!(
        call(OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    assert_eq!(call(SEND, 0, 0).0, NO_PROCESS);
    if id == 1 {
        // The peer only replies after the first ping. Exercise FIFO, overflow and empty.
        let capacity = IPC_CAPACITY as u64;
        for word in 0..capacity {
            assert_eq!(call(SEND, id, word).0, 0)
        }
        assert_eq!(call(SEND, id, capacity).0, AGAIN);
        for word in 0..capacity {
            assert_eq!(call(RECEIVE, 0, 0), (0, id, word))
        }
        assert_eq!(call(RECEIVE, 0, 0).0, AGAIN);
    }
    assert_eq!(call(BUFFER, 0, 0), (0, 4096, (id == 1) as u64));
    assert_eq!(call(BUFFER, 1, 0).0, DENIED);
    // A single atomic word in the kernel-granted page, RW in PID 1 and RO in PID 2.
    let shared = unsafe { &*(SHARED_BASE as *const AtomicU64) };
    let peer = 3 - id;
    let start = call(TIME_NS, 0, 0).0;
    if id == 1 {
        assert_eq!(shared.load(SeqCst), 0);
        shared.store(0x4b415a55, SeqCst);
        assert_eq!(call(SEND, peer, 42).0, 0)
    }
    loop {
        let (status, from, value) = call(RECEIVE, 0, 0);
        if status == 0 {
            assert_eq!(from, peer);
            if id == 2 {
                assert_eq!(value, 42);
                assert_eq!(shared.load(SeqCst), 0x4b415a55);
                assert_eq!(call(SEND, peer, value + 1).0, 0);
            } else {
                assert_eq!(value, 43)
            }
            assert_eq!(PRIVATE.load(SeqCst), id);
            if id == INIT_PID {
                // Start the graphical session, then stay resident until it ends.
                assert_eq!(call(START_SESSION, 0, 0).0, 0);
                assert_eq!(call(BUFFER, 0, 0).0, DENIED);
                exit(0);
            }
            exit(value)
        }
        assert_eq!(status, AGAIN);
        assert!(call(TIME_NS, 0, 0).0 - start < 2_000_000_000);
        call(YIELD, 0, 0);
    }
}
