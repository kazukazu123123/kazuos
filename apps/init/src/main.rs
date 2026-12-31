#![no_main]
#![no_std]
extern crate alloc;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kazuos_abi::*;

use kazuos_runtime::{
    call, call3, dir_read, exit, file_close, file_info, file_ioctl, file_open, file_read,
    file_write, ipc_close, ipc_create, ipc_open, ipc_receive, ipc_send, kdm_claim,
    kdm_device_reply, kdm_device_request, kdm_port_read, kdm_port_write, kdm_register_device,
    kdm_register_device_auto, kdm_release,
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
    let fd = file_open("/bin/init.kxe").unwrap();
    assert_eq!(file_info(fd).unwrap().0, FILE_KIND_FILE);
    // The KXE header precedes the ELF: magic, version, offset.
    let mut header = [0; 20];
    assert_eq!(file_read(fd, &mut header), Ok(20));
    assert_eq!(&header[..4], b"KXE\0");
    assert_eq!(&header[16..], b"\x7fELF");
    let mut magic = [0; 4];
    assert_eq!(dir_read(fd, &mut magic), Err(NOT_DIRECTORY));
    assert_eq!(file_close(fd), Ok(()));
    assert_eq!(file_read(fd, &mut magic), Err(BAD_FD));
    let mut names = [[0; 16]; 12];
    let mut lens = [0; 12];
    let list = |path: &str, names: &mut [[u8; 16]; 12], lens: &mut [usize; 12]| {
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
    assert!(
        root.contains(&b"bin".as_slice())
            && root.contains(&b"dev".as_slice())
            && root.contains(&b"drv".as_slice())
    );
    let count = list("/bin/", &mut names, &mut lens);
    let bin: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    for app in [
        &b"init.kxe"[..],
        b"desktop.kxe",
        b"notes.kxe",
        b"calculator.kxe",
        b"paint.kxe",
        b"taskmgr.kxe",
        b"files.kxe",
        b"launcher.kxe",
    ] {
        assert!(bin.contains(&app), "missing /bin entry");
    }
    // Drivers live apart in /drv as .kdm, never in /bin.
    assert!(!bin.contains(&b"rtc.kdm".as_slice()));
    let count = list("/drv", &mut names, &mut lens);
    let drv: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    assert!(drv.contains(&b"rtc.kdm".as_slice()));
    let count = list("/dev/input", &mut names, &mut lens);
    let dev: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    assert!(dev.contains(&b"mouse".as_slice()) && dev.contains(&b"keyboard".as_slice()));
    // /dev/null and /dev/zero are the writable devices: writes are
    // discarded, null reads as EOF, zero reads as zeros, and
    // IOCTL_INFO answers on any fd while unknown requests fail.
    let count = list("/dev", &mut names, &mut lens);
    let dev: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
    assert!(
        dev.contains(&b"input".as_slice())
            && dev.contains(&b"null".as_slice())
            && dev.contains(&b"zero".as_slice())
    );
    let null = file_open(DEV_NULL).unwrap();
    assert_eq!(file_info(null).unwrap().0, FILE_KIND_DEVICE);
    assert_eq!(file_ioctl(null, IOCTL_INFO, 0).unwrap().0, FILE_KIND_DEVICE);
    assert_eq!(file_ioctl(null, 999, 0), Err(INVALID));
    assert_eq!(file_write(null, b"discard me"), Ok(10));
    assert_eq!(file_read(null, &mut magic), Ok(0));
    assert_eq!(file_close(null), Ok(()));
    let zero = file_open(DEV_ZERO).unwrap();
    let mut zeros = [0xff; 16];
    assert_eq!(file_read(zero, &mut zeros), Ok(16));
    assert!(zeros.iter().all(|&b| b == 0));
    assert_eq!(file_write(zero, b"x"), Ok(1));
    assert_eq!(file_close(zero), Ok(()));
    // Regular files and directories refuse writes.
    let fd = file_open("/bin/init.kxe").unwrap();
    assert_eq!(file_write(fd, b"x"), Err(READ_ONLY));
    assert_eq!(file_ioctl(fd, IOCTL_INFO, 0).unwrap().0, FILE_KIND_FILE);
    assert_eq!(file_close(fd), Ok(()));
    let fd = file_open("/bin").unwrap();
    assert_eq!(file_write(fd, b"x"), Err(IS_DIRECTORY));
    assert_eq!(file_close(fd), Ok(()));
    if id == 1 {
        // KDM sample: claim the RTC ports and read the seconds
        // register. No sound, no catalog driver yet; this proves
        // the claim, mediated port I/O, and release path. Kernel
        // ports and the PS/2 IRQ stay unclaimable.
        assert_eq!(kdm_claim(KDM_PORTS, 0x60, 1), Err(DENIED));
        assert_eq!(kdm_claim(KDM_IRQ, 1, 0), Err(DENIED));
        assert_eq!(kdm_claim(KDM_MMIO, 0, 4096), Err(INVALID));
        assert_eq!(kdm_port_read(0x71, 1), Err(DENIED));
        kdm_claim(KDM_PORTS, 0x70, 2).unwrap();
        assert_eq!(kdm_claim(KDM_PORTS, 0x70, 2), Err(ALREADY_EXISTS));
        // Wait out an RTC update cycle, then read seconds. The
        // value is BCD unless the binary-mode bit says otherwise.
        let mut seconds = 0;
        for _ in 0..100 {
            kdm_port_write(0x70, 1, 0x8a).unwrap();
            if kdm_port_read(0x71, 1).unwrap() & 0x80 == 0 {
                kdm_port_write(0x70, 1, 0x80).unwrap();
                seconds = kdm_port_read(0x71, 1).unwrap();
                break;
            }
            call(YIELD, 0, 0);
        }
        let decoded = (seconds >> 4) * 10 + (seconds & 0xf);
        assert!(seconds < 60 || decoded < 60, "RTC seconds {seconds:#x}");
        kdm_release(KDM_PORTS, 0x70, 2).unwrap();
        assert_eq!(kdm_port_read(0x71, 1), Err(DENIED));
        assert_eq!(kdm_release(KDM_PORTS, 0x70, 2), Err(NOT_FOUND));
    }
    if id == 1 {
        // Device registration: publish a nested node, serve one
        // read and one ioctl by hand, then unregister. The node
        // lists under /dev and its implied parent directory.
        assert_eq!(kdm_register_device("input/mouse"), Err(DENIED));
        assert_eq!(kdm_register_device("Bad Name"), Err(INVALID));
        assert_eq!(kdm_register_device("../etc"), Err(INVALID));
        let reg = kdm_register_device("audio/selftest").unwrap();
        assert_eq!(kdm_register_device("audio/selftest"), Err(ALREADY_EXISTS));
        let count = list("/dev", &mut names, &mut lens);
        let dev: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
        assert!(dev.contains(&b"audio".as_slice()));
        let count = list("/dev/audio", &mut names, &mut lens);
        let audio: alloc::vec::Vec<&[u8]> = (0..count).map(|i| &names[i][..lens[i]]).collect();
        assert!(audio.contains(&b"selftest".as_slice()));
        let fd = file_open("/dev/audio/selftest").unwrap();
        assert_eq!(file_info(fd).unwrap().0, FILE_KIND_DEVICE);
        assert_eq!(file_ioctl(fd, IOCTL_INFO, 0).unwrap().0, FILE_KIND_DEVICE);
        // Submit a read without the blocking wrapper: AGAIN
        // while in flight, then the reply on the repeat call.
        let mut buf = [0; 16];
        assert_eq!(
            call3(FILE_READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64).0,
            AGAIN
        );
        let mut payload = [0; 64];
        let request = kdm_device_request(reg, &mut payload).unwrap().unwrap();
        assert_eq!(request.op, KDM_OP_READ);
        assert_eq!(request.arg, 16);
        assert_eq!(kdm_device_reply(request.id, 5, b"hello"), Ok(()));
        assert_eq!(file_read(fd, &mut buf), Ok(5));
        assert_eq!(&buf[..5], b"hello");
        // A write forwards its payload to the driver.
        assert_eq!(call3(FILE_WRITE, fd, b"ping".as_ptr() as u64, 4).0, AGAIN);
        let request = kdm_device_request(reg, &mut payload).unwrap().unwrap();
        assert_eq!(request.op, KDM_OP_WRITE);
        assert_eq!(request.data, b"ping");
        assert_eq!(kdm_device_reply(request.id, 4, b""), Ok(()));
        assert_eq!(file_write(fd, b"ping"), Ok(4));
        // Closing the fd queues a close operation for the driver.
        assert_eq!(file_close(fd), Ok(()));
        let request = kdm_device_request(reg, &mut payload).unwrap().unwrap();
        assert_eq!(request.op, KDM_OP_CLOSE);
        // Unregistering removes the node.
        assert_eq!(file_close(reg), Ok(()));
        assert_eq!(file_open("/dev/audio/selftest"), Err(NOT_FOUND));
        assert_eq!(file_open("/dev/audio"), Err(NOT_FOUND));
        // Auto-numbering: a trailing '#' takes the lowest free
        // number, exact names still collide, and a freed number
        // is reused. The catalog /dev/rtc does not block rtc0.
        assert_eq!(kdm_register_device_auto("rt#c"), Err(INVALID));
        assert_eq!(kdm_register_device_auto("#"), Err(INVALID));
        assert_eq!(kdm_register_device_auto("input/mouse#"), Err(DENIED));
        let (reg0, name0) = kdm_register_device_auto("rtc#").unwrap();
        assert_eq!(name0, "rtc0");
        let (reg1, name1) = kdm_register_device_auto("rtc#").unwrap();
        assert_eq!(name1, "rtc1");
        assert_eq!(kdm_register_device("rtc0"), Err(ALREADY_EXISTS));
        let fd = file_open("/dev/rtc0").unwrap();
        assert_eq!(file_close(fd), Ok(()));
        assert_eq!(file_close(reg0), Ok(()));
        let (reg2, name2) = kdm_register_device_auto("rtc#").unwrap();
        assert_eq!(name2, "rtc0");
        assert_eq!(file_close(reg1), Ok(()));
        assert_eq!(file_close(reg2), Ok(()));
        assert_eq!(file_open("/dev/rtc0"), Err(NOT_FOUND));
        assert_eq!(file_open("/dev/rtc1"), Err(NOT_FOUND));
    }
    assert_eq!(file_open("/nope"), Err(NOT_FOUND));
    assert_eq!(file_open("/../etc"), Err(INVALID));
    assert_eq!(file_open("bin/init.kxe"), Err(INVALID));
    // Duplicate slashes and inner ".." normalize away.
    let fd = file_open("//bin/../bin//init.kxe").unwrap();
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
    // Closing the creator removes the name. The name carries
    // the ID: both boot instances run this at once.
    let temp_name = alloc::format!("init-temp-{id}");
    let temp = ipc_create(&temp_name).unwrap();
    assert_eq!(ipc_close(temp), Ok(()));
    assert_eq!(ipc_open(&temp_name), Err(NOT_FOUND));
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
