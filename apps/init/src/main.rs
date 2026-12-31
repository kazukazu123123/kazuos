#![no_main]
#![no_std]
extern crate alloc;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kazuos_abi::*;

use kazuos_runtime::{
    call, dir_read, exit, file_close, file_info, file_open, file_read, ipc_close, ipc_create,
    ipc_open, ipc_receive, ipc_send,
};

static PRIVATE: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(id: u64) -> ! {
    assert_eq!(call(GET_PID, 0, 0).0, id);
    assert_eq!(PRIVATE.swap(id, SeqCst), 0);
    assert_eq!(call(999, 0, 0).0, UNKNOWN);
    assert_eq!(call(DISPLAY_MODE, 0, 0).0, DENIED);
    assert_eq!(
        call(FILE_OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    // Read-only initramfs at the root, with /dev as a virtual tree.
    let fd = file_open("/bin/init").unwrap();
    assert_eq!(file_info(fd).unwrap().0, FILE_KIND_FILE);
    let mut magic = [0; 4];
    assert_eq!(file_read(fd, &mut magic), Ok(4));
    assert_eq!(&magic, b"\x7fELF");
    assert_eq!(dir_read(fd, &mut magic), Err(NOT_DIRECTORY));
    assert_eq!(file_close(fd), Ok(()));
    assert_eq!(file_read(fd, &mut magic), Err(BAD_FD));
    let mut names = [[0; 16]; 8];
    let mut lens = [0; 8];
    let list = |path: &str, names: &mut [[u8; 16]; 8], lens: &mut [usize; 8]| {
        let fd = file_open(path).unwrap();
        assert_eq!(file_info(fd).unwrap().0, FILE_KIND_DIR);
        let mut count = 0;
        while let Some((len, _, _)) = dir_read(fd, &mut names[count]).unwrap() {
            lens[count] = len;
            count += 1;
        }
        assert_eq!(file_read(fd, &mut [0; 4]), Err(IS_DIRECTORY));
        assert_eq!(file_close(fd), Ok(()));
        count
    };
    let count = list("/", &mut names, &mut lens);
    let root: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    assert!(root.contains(&b"bin".as_slice()) && root.contains(&b"dev".as_slice()));
    let count = list("/bin/", &mut names, &mut lens);
    let bin: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    for app in [
        &b"init"[..],
        b"desktop",
        b"notes",
        b"calculator",
        b"paint",
        b"taskmgr",
        b"files",
    ] {
        assert!(bin.contains(&app), "missing /bin entry");
    }
    let count = list("/dev/input", &mut names, &mut lens);
    let dev: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    assert!(dev.contains(&b"mouse".as_slice()) && dev.contains(&b"keyboard".as_slice()));
    assert_eq!(file_open("/nope"), Err(NOT_FOUND));
    assert_eq!(file_open("/../etc"), Err(INVALID));
    assert_eq!(file_open("bin/init"), Err(INVALID));
    // Duplicate slashes and inner ".." normalize away.
    let fd = file_open("//bin/../bin//init").unwrap();
    assert_eq!(file_close(fd), Ok(()));
    // Named channels: this instance creates init-<id>, and the
    // peer opens it by name. Reserved names and bad names fail.
    let inbox_name = alloc::format!("init-{id}");
    let inbox = ipc_create(&inbox_name).unwrap();
    assert_eq!(ipc_create(&inbox_name), Err(ALREADY_EXISTS));
    assert_eq!(ipc_create(DESKTOP_CHANNEL), Err(DENIED));
    assert_eq!(ipc_create("win-999"), Err(DENIED));
    assert_eq!(ipc_create("Bad Name"), Err(INVALID));
    assert_eq!(ipc_open("no-such-channel"), Err(NOT_FOUND));
    // Closing the creator removes the name.
    let temp = ipc_create("init-temp").unwrap();
    assert_eq!(ipc_close(temp), Ok(()));
    assert_eq!(ipc_open("init-temp"), Err(NOT_FOUND));
    assert_eq!(ipc_close(temp), Err(BAD_FD));
    if id == 1 {
        // Exercise FIFO order, overflow, empty and sender identity
        // through a sender fd opened on the own channel.
        let own = ipc_open(&inbox_name).unwrap();
        let capacity = IPC_CAPACITY as u64;
        for word in 0..capacity {
            assert_eq!(ipc_send(own, word), Ok(()))
        }
        assert_eq!(ipc_send(own, capacity), Err(AGAIN));
        for word in 0..capacity {
            assert_eq!(ipc_receive(inbox), Some((id, INIT_IMAGE as u64, word)))
        }
        assert_eq!(ipc_receive(inbox), None);
        // A sender fd may not receive.
        assert_eq!(call(IPC_RECEIVE, own, 0).0, DENIED);
        assert_eq!(ipc_close(own), Ok(()));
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
    let peer_name = alloc::format!("init-{peer}");
    let start = call(MONOTONIC_NS, 0, 0).0;
    // The peer creates its channel at the same boot stage; retry
    // until it exists instead of assuming a start order.
    let peer_fd = loop {
        match ipc_open(&peer_name) {
            Ok(fd) => break fd,
            Err(NOT_FOUND) => {
                assert!(call(MONOTONIC_NS, 0, 0).0 - start < 2_000_000_000);
                call(YIELD, 0, 0);
            }
            Err(error) => panic!("peer channel: {error}"),
        }
    };
    if id == 1 {
        assert_eq!(shared.load(SeqCst), 0);
        shared.store(0x4b415a55, SeqCst);
        assert_eq!(ipc_send(peer_fd, 42), Ok(()))
    }
    loop {
        if let Some((from, _image, value)) = ipc_receive(inbox) {
            assert_eq!(from, peer);
            if id == 2 {
                assert_eq!(value, 42);
                assert_eq!(shared.load(SeqCst), 0x4b415a55);
                assert_eq!(ipc_send(peer_fd, value + 1), Ok(()));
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
        assert!(call(MONOTONIC_NS, 0, 0).0 - start < 2_000_000_000);
        call(YIELD, 0, 0);
    }
}
