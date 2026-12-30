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

// OPEN and LOG copy only bounded private user bytes; no pointer is retained.
pub fn dispatch(n: u64, a: u64, b: u64) -> (u64, u64, u64, bool) {
    let result = match n {
        EXIT => {
            scheduler::terminate(a);
            return (0, 0, 0, true);
        }
        YIELD => return (0, 0, 0, true),
        PID => scheduler::pid(),
        TIME_NS => time::now_ns(),
        CLOCK => crate::devices::clock(),
        LAUNCH | END_APP if scheduler::pid() != DESKTOP => DENIED,
        LAUNCH | END_APP => crate::process::request(n, a, b),
        PROCESS_INFO => return scheduler::process_info(a as usize),
        START_SESSION if scheduler::pid() == INIT_PID => crate::process::start_session(),
        START_SESSION => DENIED,
        BUFFER => match crate::arch::paging::user::grant(a) {
            Some((bytes, writable)) => return (0, bytes, writable, false),
            None => DENIED,
        },
        DISPLAY | PRESENT if scheduler::pid() != DESKTOP => DENIED,
        DISPLAY => return crate::devices::mode(),
        PRESENT => {
            crate::devices::present();
            0
        }
        OPEN | READ | CLOSE | NEXT_INPUT => {
            if scheduler::pid() != DESKTOP {
                return (DENIED, 0, 0, false);
            }
            let (r, x, y) = scheduler::files(|files| files.io(n, a, b));
            return (r, x, y, false);
        }
        LOG => {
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
        WAIT => {
            scheduler::wait_event(a);
            return (0, 0, 0, true);
        }
        SEND => scheduler::send(a, b),
        RECEIVE => match scheduler::recv() {
            Some((from, value)) => return (0, from, value, false),
            None => AGAIN,
        },
        _ => UNKNOWN,
    };
    (result, 0, 0, false)
}
