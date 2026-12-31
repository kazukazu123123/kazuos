// Named IPC channels. A channel is a bounded mailbox registered
// under a unique name: the creator holds the receiving end, and
// anyone who opens the name holds a sending end. The kernel
// attaches the sender PID and image to every message, so receivers
// validate who sent a request instead of trusting its contents.
// Closing the creator end, or the creator exiting, removes the
// name and closes the channel; later sends through a stale sender
// fd return NOT_FOUND instead of reaching a new occupant.
use crate::bsp::Cell;
use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
};
use kazuos_abi::*;

pub struct Channel {
    name: String,
    creator: u64,
    queue: Cell<VecDeque<(u64, u64, u64)>>,
    closed: Cell<bool>,
}
// The BSP is the only CPU and every access runs in syscall
// context with interrupts masked through bsp::Cell, so sharing a
// channel between task descriptor tables never races.
unsafe impl Send for Channel {}
unsafe impl Sync for Channel {}
impl Channel {
    pub fn creator(&self) -> u64 {
        self.creator
    }
    pub fn send(&self, pid: u64, image: u64, value: u64) -> u64 {
        if self.closed.with(|closed| *closed) {
            return NOT_FOUND;
        }
        self.queue.with(|queue| {
            if queue.len() >= IPC_CAPACITY {
                AGAIN
            } else {
                queue.push_back((pid, image, value));
                0
            }
        })
    }
    pub fn receive(&self) -> Option<(u64, u64, u64)> {
        self.queue.with(|queue| queue.pop_front())
    }
    pub fn pending(&self) -> bool {
        self.queue.with(|queue| !queue.is_empty())
    }
    // Remove the name if it still points at this channel, and stop
    // stale sender fds from queueing into it.
    pub fn close(self: &Arc<Self>) {
        self.closed.with(|closed| *closed = true);
        REGISTRY.with(|registry| {
            if registry
                .get(&self.name)
                .is_some_and(|channel| Arc::ptr_eq(channel, self))
            {
                registry.remove(&self.name);
            }
        });
    }
}

static REGISTRY: Cell<BTreeMap<String, Arc<Channel>>> = Cell::new(BTreeMap::new());

fn valid_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= IPC_NAME_MAX
        && name
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}
// The compositor name and the per-window names are reserved, so a
// client cannot squat on the channel another process is expected
// to create and impersonate it.
fn reserved(name: &str, pid: u64) -> bool {
    if name == DESKTOP_CHANNEL {
        return pid != DESKTOP;
    }
    if let Some(owner) = name.strip_prefix("win-") {
        return owner.parse::<u64>() != Ok(pid);
    }
    false
}
pub fn create(name: &[u8], pid: u64) -> Result<Arc<Channel>, u64> {
    if !valid_name(name) {
        return Err(INVALID);
    }
    // valid_name admits ASCII only, so this cannot fail.
    let name = String::from(core::str::from_utf8(name).unwrap());
    if reserved(&name, pid) {
        return Err(DENIED);
    }
    REGISTRY.with(|registry| {
        if registry.contains_key(&name) {
            return Err(ALREADY_EXISTS);
        }
        let channel = Arc::new(Channel {
            name: name.clone(),
            creator: pid,
            queue: Cell::new(VecDeque::new()),
            closed: Cell::new(false),
        });
        registry.insert(name, channel.clone());
        Ok(channel)
    })
}
pub fn open(name: &[u8]) -> Result<Arc<Channel>, u64> {
    if !valid_name(name) {
        return Err(INVALID);
    }
    let name = core::str::from_utf8(name).unwrap();
    REGISTRY.with(|registry| registry.get(name).cloned().ok_or(NOT_FOUND))
}
