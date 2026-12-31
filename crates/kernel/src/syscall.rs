use crate::{scheduler, time};
use kazuos_abi::*;
use kazuos_boot_protocol::PAGE;

// FILE_OPEN, IPC_CREATE, IPC_OPEN and LOG_WRITE copy only bounded
// user bytes; no pointer is retained.
pub fn dispatch(n: u64, a: u64, b: u64, c: u64) -> (u64, u64, u64, bool) {
    let result = match n {
        EXIT => {
            scheduler::terminate(a);
            return (0, 0, 0, true);
        }
        YIELD => return (0, 0, 0, true),
        GET_PID => scheduler::pid(),
        MONOTONIC_NS => time::now_ns(),
        BOOT_CLOCK => crate::devices::clock(),
        APP_LAUNCH | APP_TERMINATE | SURFACE_RESIZE if scheduler::pid() != DESKTOP => DENIED,
        APP_LAUNCH | APP_TERMINATE | SURFACE_RESIZE => crate::process::request(n, a, b),
        // Driver load/unload goes through the same mailbox to
        // the boot task, which owns every process handle. Only
        // the desktop, as session owner, may ask.
        KDM_LOAD | KDM_UNLOAD if scheduler::pid() != DESKTOP => DENIED,
        KDM_LOAD | KDM_UNLOAD => crate::process::request(n, 1, a),
        GET_PROCESS_INFO => return scheduler::process_info(a as usize),
        MEMORY_INFO => return scheduler::memory_info(),
        CPU_INFO => return scheduler::cpu_info(),
        START_SESSION if scheduler::pid() == INIT_PID => crate::process::start_session(),
        START_SESSION => DENIED,
        SURFACE_INFO => match crate::arch::paging::user::grant(a) {
            Some((bytes, writable)) => return (0, bytes, writable, false),
            None => DENIED,
        },
        DISPLAY_MODE | DISPLAY_PRESENT if scheduler::pid() != DESKTOP => DENIED,
        DISPLAY_MODE => return crate::devices::mode(),
        DISPLAY_PRESENT => {
            crate::devices::present();
            0
        }
        FILE_OPEN | FILE_READ | FILE_WRITE | FILE_IOCTL | FILE_CLOSE | DIR_READ | FILE_INFO
        | INPUT_NEXT_FD | IPC_CREATE | IPC_OPEN | IPC_SEND | IPC_RECEIVE | IPC_CLOSE
        | KDM_REGISTER_DEVICE | KDM_DEVICE_REQUEST | KDM_DEVICE_REPLY => {
            let (pid, image) = (scheduler::pid(), scheduler::image());
            // Read the driver flag before scheduler::files borrows
            // the run queue; asking again inside would reborrow it.
            let caller = crate::fs::Caller {
                pid,
                image,
                driver: scheduler::is_driver(),
            };
            let (r, x, y) = scheduler::files(|files| files.io(n, a, b, c, caller));
            // RDX carries a PID to wake instead of a payload for
            // a queued IPC message, a queued device request, and
            // a completed device reply.
            if (n == IPC_SEND && r == 0)
                || (matches!(n, FILE_READ | FILE_WRITE | FILE_IOCTL) && r == AGAIN && x != 0)
                || (n == KDM_DEVICE_REPLY && r == 0)
            {
                scheduler::wake_pid(x);
                return (r, 0, 0, false);
            }
            return (r, x, y, false);
        }
        KDM_CLAIM => {
            let (r, va) = crate::kdm::claim(scheduler::pid(), a, b, c);
            return (r, va, 0, false);
        }
        KDM_RELEASE => crate::kdm::release(scheduler::pid(), a, b, c),
        KDM_PORT_READ => {
            let (r, value) = crate::kdm::port_read(scheduler::pid(), a, b);
            return (r, value, 0, false);
        }
        KDM_PORT_WRITE => crate::kdm::port_write(scheduler::pid(), a, b, c),
        KDM_IRQ_WAIT => crate::kdm::irq_wait(scheduler::pid(), a),
        LOG_WRITE => {
            let mut buf = [0; 512];
            match crate::arch::paging::user::copy_bytes(a, b, &mut buf) {
                Some(bytes) => match core::str::from_utf8(bytes) {
                    Ok(text) => {
                        crate::debug::user_line(format_args!(
                            "[USER] pid={} {}\n",
                            scheduler::pid(),
                            text
                        ));
                        0
                    }
                    Err(_) => INVALID,
                },
                None => INVALID,
            }
        }
        MEM_ALLOC => match crate::arch::paging::user::mem_alloc(a) {
            Ok(va) => {
                scheduler::add_bytes((a * PAGE) as i64);
                va
            }
            Err(e) => e,
        },
        MEM_FREE => match crate::arch::paging::user::mem_free(a, b) {
            Ok(()) => {
                scheduler::add_bytes(-((b * PAGE) as i64));
                0
            }
            Err(e) => e,
        },
        WAIT_EVENT => {
            scheduler::wait_event(a);
            return (0, 0, 0, true);
        }
        _ => UNKNOWN,
    };
    (result, 0, 0, false)
}
