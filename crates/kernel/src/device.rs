// Driver-registered device nodes under /dev. A KDM driver
// registers a name, the kernel lists it in the /dev tree, and
// file operations on an opened node become requests in the
// device queue. The driver takes one request at a time with
// KDM_DEVICE_REQUEST and answers with KDM_DEVICE_REPLY; the
// kernel copies payloads through its own buffers, so neither
// side ever sees the other's pointers. One request is in flight
// per open fd: the submitting call returns AGAIN, repeating it
// polls, and the runtime wrappers turn that into a blocking
// operation. Closing the registration, or the driver exiting,
// removes the node and completes every pending request with
// NOT_FOUND, so no caller waits on a dead driver.
use crate::{bsp::Cell, time};
use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
    vec::Vec,
};
use kazuos_abi::*;

// A request the driver leaves unanswered this long completes
// with AGAIN, which unsticks the caller's fd.
const TIMEOUT_NS: u64 = 5_000_000_000;
// Queued plus in-flight requests per device. One per open fd is
// the real bound; this only caps kernel heap use.
const MAX_REQUESTS: usize = 64;

pub struct Request {
    pub id: u64,
    pub handle: u64,
    pub op: u64,
    // Read capacity, write length, or the ioctl request number.
    pub arg: u64,
    // Write payload, or the ioctl argument as a little-endian u64.
    pub data: Vec<u8>,
    caller: u64,
    deadline: u64,
    taken: bool,
    cancelled: bool,
    // Result code and read data once the driver replies.
    done: Option<(u64, Vec<u8>)>,
}
struct Inner {
    queue: VecDeque<u64>,
    requests: BTreeMap<u64, Request>,
    next_id: u64,
    next_handle: u64,
    closed: bool,
}
pub struct Device {
    name: String,
    owner: u64,
    inner: Cell<Inner>,
}
// The BSP is the only CPU and every access runs in syscall
// context with interrupts masked through bsp::Cell, so sharing a
// device between descriptor tables never races.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

static REGISTRY: Cell<BTreeMap<String, Arc<Device>>> = Cell::new(BTreeMap::new());

fn valid_name(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > KDM_DEVICE_NAME_MAX {
        return false;
    }
    // Components of [a-z0-9_-] joined by single slashes. Empty,
    // dot and dot-dot components never match the character set.
    name.split(|b| *b == b'/').all(|part| {
        !part.is_empty()
            && part
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    })
}
// The built-in nodes and their parent keep their names, so a
// driver cannot shadow the input devices or the sink devices.
fn reserved(name: &str) -> bool {
    matches!(name, "input" | "null" | "zero") || name.starts_with("input/")
}
pub fn register(name: &[u8], pid: u64, image: u64) -> Result<Arc<Device>, u64> {
    if !KDM_DRIVER_IMAGES.contains(&(image as usize)) {
        return Err(DENIED);
    }
    // A trailing '#' asks for auto-numbering: the kernel
    // appends the lowest free decimal number to the prefix, so
    // registering "rtc#" twice publishes rtc0 and rtc1. The
    // prefix itself must be a valid name, and '#' anywhere else
    // fails the character set.
    let (name, numbered) = match name.strip_suffix(b"#") {
        Some(prefix) => (prefix, true),
        None => (name, false),
    };
    if !valid_name(name) {
        return Err(INVALID);
    }
    // valid_name admits ASCII only, so this cannot fail.
    let prefix = String::from(core::str::from_utf8(name).unwrap());
    if !numbered && reserved(&prefix) {
        return Err(DENIED);
    }
    REGISTRY.with(|registry| {
        let name = if numbered {
            // Lowest free number, so a number freed by
            // unregistering is reused before higher ones. The
            // assigned name must still fit the name limit.
            let mut found = None;
            for number in 0..=9999u32 {
                let candidate = alloc::format!("{prefix}{number}");
                if candidate.len() > KDM_DEVICE_NAME_MAX {
                    break;
                }
                if reserved(&candidate) {
                    return Err(DENIED);
                }
                if !registry.contains_key(&candidate) {
                    found = Some(candidate);
                    break;
                }
            }
            found.ok_or(ALREADY_EXISTS)?
        } else {
            if registry.contains_key(&prefix) {
                return Err(ALREADY_EXISTS);
            }
            prefix
        };
        let device = Arc::new(Device {
            name: name.clone(),
            owner: pid,
            inner: Cell::new(Inner {
                queue: VecDeque::new(),
                requests: BTreeMap::new(),
                next_id: 1,
                next_handle: 1,
                closed: false,
            }),
        });
        registry.insert(name, device.clone());
        log!("INFO", "kdm: pid={pid} registered /dev/{}", device.name);
        Ok(device)
    })
}
pub fn lookup(name: &[u8]) -> Option<Arc<Device>> {
    let name = core::str::from_utf8(name).ok()?;
    REGISTRY.with(|registry| registry.get(name).cloned())
}
// Every registered name, for directory listings.
pub fn names() -> Vec<String> {
    REGISTRY.with(|registry| registry.keys().cloned().collect())
}

impl Device {
    pub fn owner(&self) -> u64 {
        self.owner
    }
    // The assigned node name, relative to /dev. For an
    // auto-numbered registration this carries the number the
    // kernel picked.
    pub fn name(&self) -> &str {
        &self.name
    }
    // A fresh per-open handle, so the driver can keep state per
    // opener and tell opens apart in requests.
    pub fn open_handle(&self) -> u64 {
        self.inner.with(|inner| {
            let handle = inner.next_handle;
            inner.next_handle += 1;
            handle
        })
    }
    pub fn is_closed(&self) -> bool {
        self.inner.with(|inner| inner.closed)
    }
    // Queue one request. Returns its ID, or AGAIN when the queue
    // is full and NOT_FOUND once the device is gone.
    pub fn submit(
        &self,
        handle: u64,
        op: u64,
        arg: u64,
        data: Vec<u8>,
        caller: u64,
    ) -> Result<u64, u64> {
        self.inner.with(|inner| {
            if inner.closed {
                return Err(NOT_FOUND);
            }
            if inner.requests.len() >= MAX_REQUESTS {
                return Err(AGAIN);
            }
            let id = inner.next_id;
            inner.next_id += 1;
            inner.queue.push_back(id);
            inner.requests.insert(
                id,
                Request {
                    id,
                    handle,
                    op,
                    arg,
                    data,
                    caller,
                    deadline: time::now_ns() + TIMEOUT_NS,
                    taken: false,
                    cancelled: false,
                    done: None,
                },
            );
            Ok(id)
        })
    }
    // The next queued request for the driver to serve. Expired
    // and cancelled requests are completed or dropped here, so
    // the driver never works on a request nobody waits for.
    pub fn take(&self) -> Option<Request> {
        self.inner.with(|inner| {
            loop {
                let id = inner.queue.pop_front()?;
                let request = inner.requests.get_mut(&id)?;
                if request.cancelled {
                    inner.requests.remove(&id);
                    continue;
                }
                if time::now_ns() > request.deadline {
                    request.done = Some((AGAIN, Vec::new()));
                    continue;
                }
                request.taken = true;
                // Hand the driver a copy; the stored request keeps
                // the caller, deadline and reply slot.
                return Some(Request {
                    id: request.id,
                    handle: request.handle,
                    op: request.op,
                    arg: request.arg,
                    data: request.data.clone(),
                    caller: request.caller,
                    deadline: request.deadline,
                    taken: true,
                    cancelled: false,
                    done: None,
                });
            }
        })
    }
    pub fn queued(&self) -> bool {
        self.inner.with(|inner| !inner.queue.is_empty())
    }
    // Complete a request with the driver's result and read data.
    // Returns the caller PID to wake, or NOT_FOUND for an unknown
    // or already-expired request ID.
    pub fn reply(&self, id: u64, result: u64, data: Vec<u8>) -> Result<u64, u64> {
        self.inner.with(|inner| {
            let Some(request) = inner.requests.get_mut(&id) else {
                return Err(NOT_FOUND);
            };
            if request.done.is_some() || request.cancelled {
                inner.requests.remove(&id);
                return Err(NOT_FOUND);
            }
            // A count past what the request allows would make the
            // kernel copy bytes the driver never sent, so it
            // completes as INVALID instead. Error codes pass.
            let limit = match request.op {
                KDM_OP_READ => request.arg.min(data.len() as u64),
                KDM_OP_WRITE => request.arg,
                _ => 0,
            };
            let result = if result <= KDM_DEVICE_MAX as u64 && result > limit {
                INVALID
            } else {
                result
            };
            request.done = Some((result, data));
            Ok(request.caller)
        })
    }
    // Poll one submitted request from the caller's side. None
    // while it is still in flight; the completed result is
    // consumed exactly once. An expired request completes with
    // AGAIN here even if the driver never took it.
    pub fn poll(&self, id: u64) -> Option<(u64, Vec<u8>)> {
        self.inner.with(|inner| {
            let request = inner.requests.get_mut(&id)?;
            if request.done.is_none() && time::now_ns() > request.deadline {
                request.done = Some((AGAIN, Vec::new()));
            }
            let done = request.done.take()?;
            inner.requests.remove(&id);
            Some(done)
        })
    }
    pub fn ready(&self, id: u64) -> bool {
        self.inner.with(|inner| {
            inner
                .requests
                .get(&id)
                .is_some_and(|request| request.done.is_some() || time::now_ns() > request.deadline)
        })
    }
    // The opener went away: drop a queued request, or mark a
    // taken one so the reply is discarded.
    pub fn cancel(&self, id: u64) {
        self.inner.with(|inner| {
            if let Some(request) = inner.requests.get_mut(&id) {
                if request.taken && request.done.is_none() {
                    request.cancelled = true;
                } else {
                    inner.requests.remove(&id);
                }
            }
        })
    }
    // Remove the node and fail every pending request. Open fds
    // keep the Arc, so their next operation sees NOT_FOUND.
    pub fn unregister(self: &Arc<Self>) {
        self.inner.with(|inner| {
            inner.closed = true;
            inner.queue.clear();
            for request in inner.requests.values_mut() {
                if request.done.is_none() {
                    request.done = Some((NOT_FOUND, Vec::new()));
                }
            }
        });
        REGISTRY.with(|registry| {
            if registry
                .get(&self.name)
                .is_some_and(|device| Arc::ptr_eq(device, self))
            {
                registry.remove(&self.name);
            }
        });
        log!("INFO", "kdm: /dev/{} unregistered", self.name);
    }
}
