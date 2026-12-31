use crate::{scheduler, time};
use kazuos_abi::*;
use kazuos_boot_protocol::PAGE;

const CAPACITY: usize = IPC_CAPACITY;
#[derive(Clone, Copy)]
pub struct Inbox {
    items: [(u64, u64); CAPACITY],
    head: usize,
    len: usize,
}
impl Inbox {
    pub const EMPTY: Self = Self {
        items: [(0, 0); CAPACITY],
        head: 0,
        len: 0,
    };
    pub fn empty(&self) -> bool {
        self.len == 0
    }
    pub fn push(&mut self, from: u64, value: u64) -> u64 {
        if self.len == CAPACITY {
            return AGAIN;
        }
        self.items[(self.head + self.len) % CAPACITY] = (from, value);
        self.len += 1;
        0
    }
    pub fn pop(&mut self) -> Option<(u64, u64)> {
        if self.len == 0 {
            return None;
        }
        let item = self.items[self.head];
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        Some(item)
    }
}

// DEVICE_OPEN and LOG_WRITE copy only bounded private user bytes; no pointer is retained.
pub fn dispatch(n: u64, a: u64, b: u64) -> (u64, u64, u64, bool) {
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
        GET_PROCESS_INFO => return scheduler::process_info(a as usize),
        MEMORY_INFO => return scheduler::memory_info(),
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
        DEVICE_OPEN | DEVICE_READ | DEVICE_CLOSE | INPUT_NEXT_FD => {
            if scheduler::pid() != DESKTOP {
                return (DENIED, 0, 0, false);
            }
            let (r, x, y) = scheduler::files(|files| files.io(n, a, b));
            return (r, x, y, false);
        }
        LOG_WRITE => {
            let mut buf = [0; 512];
            match crate::arch::paging::user::copy_bytes(a, b, &mut buf) {
                Some(bytes) => match core::str::from_utf8(bytes) {
                    Ok(text) => {
                        log!("USER", "pid={} {}", scheduler::pid(), text);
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
        IPC_SEND => scheduler::send(a, b),
        IPC_RECEIVE => match scheduler::recv() {
            Some((from, value)) => return (0, from, value, false),
            None => AGAIN,
        },
        _ => UNKNOWN,
    };
    (result, 0, 0, false)
}
