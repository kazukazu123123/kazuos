// Read-only filesystem over the initramfs, mounted at the root. The
// CPIO archive holds only regular files such as bin/init; directories
// are implied by path prefixes. /dev and /dev/input are virtual
// directories, and the devices are files in the same namespace: the
// two input devices open only for the compositor, while /dev/null
// and /dev/zero are the writable sink and zero source that give
// FILE_WRITE and FILE_IOCTL a device to act on. /dev/klog is the
// read-only kernel log ring; app LOG_WRITE text never lands in it.
use crate::{
    arch::paging::user,
    bsp::Cell,
    device::{self, Device as DriverDevice},
    input::{self, Event},
    ipc::{self, Channel},
};
use alloc::{sync::Arc, vec::Vec};
use kazuos_abi::*;

static ARCHIVE: Cell<Option<&'static [u8]>> = Cell::new(None);
// The archive range is pinned LoaderData, mapped read-only for the
// lifetime of the kernel, so the slice may be kept.
pub fn init(archive: &'static [u8]) {
    ARCHIVE.with(|a| *a = Some(archive));
}
fn archive() -> &'static [u8] {
    ARCHIVE.with(|a| a.unwrap_or(&[]))
}

struct Entry {
    name: &'static [u8],
    data: &'static [u8],
}
// Walk the validated newc archive. Malformed input simply ends the
// walk; the loader and the executable lookup already reject it.
fn entries() -> impl Iterator<Item = Entry> {
    let mut data = archive();
    core::iter::from_fn(move || {
        loop {
            let header = data.get(..110)?;
            if &header[..6] != b"070701" {
                return None;
            }
            let number = |i: usize| {
                usize::from_str_radix(core::str::from_utf8(&header[i..i + 8]).ok()?, 16).ok()
            };
            let name_end = 110usize.checked_add(number(94)?)?;
            let name = data.get(110..name_end)?.strip_suffix(&[0])?;
            let offset = name_end.checked_next_multiple_of(4)?;
            let end = offset.checked_add(number(54)?)?;
            let file = data.get(offset..end)?;
            data = data.get(end.checked_next_multiple_of(4)?..)?;
            if name == b"TRAILER!!!" {
                return None;
            }
            if number(14)? & 0o170000 == 0o100000 {
                return Some(Entry { name, data: file });
            }
        }
    })
}

const PATH_MAX: usize = 256;
// Normalize an absolute path into out without the leading slash; the
// root becomes empty. Empty components (duplicate or trailing
// slashes) and "." are dropped, ".." pops one component, and popping
// past the root is rejected.
fn normalize(path: &[u8], out: &mut [u8; PATH_MAX]) -> Option<usize> {
    if path.first() != Some(&b'/') || path.iter().any(|b| *b < 0x20 || *b == 0x7f) {
        return None;
    }
    let mut len = 0;
    let mut ends = [0usize; 32];
    let mut depth = 0;
    for part in path.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                len = if depth == 0 { 0 } else { ends[depth - 1] };
            }
            _ => {
                if depth == ends.len() {
                    return None;
                }
                let add = part.len() + usize::from(len > 0);
                if len + add > PATH_MAX {
                    return None;
                }
                if len > 0 {
                    out[len] = b'/';
                    len += 1;
                }
                out[len..len + part.len()].copy_from_slice(part);
                len += part.len();
                ends[depth] = len;
                depth += 1;
            }
        }
    }
    Some(len)
}

enum Kind {
    File {
        data: &'static [u8],
        offset: usize,
    },
    Dir {
        path: [u8; 64],
        len: usize,
        next: usize,
    },
    Device(Device),
    // Open /dev/klog: offset is an absolute ring position, so
    // reads walk the log and later reads pick up newer lines.
    Klog {
        offset: u64,
    },
    // One end of a named IPC channel in the same descriptor
    // table. Only the creator end may receive.
    Ipc {
        channel: Arc<Channel>,
        creator: bool,
    },
    // An open driver-registered /dev node. One request is in
    // flight per fd; pending holds its ID while polling.
    Driver {
        device: Arc<DriverDevice>,
        handle: u64,
        pending: Option<u64>,
    },
    // The registering driver's end of a device node. Closing it
    // unregisters the node.
    Registration {
        device: Arc<DriverDevice>,
    },
}
#[derive(Clone, Copy, PartialEq)]
enum Device {
    Mouse,
    Keyboard,
    Null,
    Zero,
}
// Who is calling: PID and image for IPC sender stamps and
// device ownership, and whether the process was loaded as a
// KDM driver. Read by dispatch before the run queue borrow.
pub struct Caller {
    pub pid: u64,
    pub image: u64,
    pub driver: bool,
}
pub struct Files([Option<Kind>; MAX_FDS]);
impl Files {
    pub fn empty() -> Self {
        Self(core::array::from_fn(|_| None))
    }
    // Closing every descriptor at exit also unregisters any IPC
    // channel this process created.
    pub fn clear(&mut self) {
        for slot in &mut self.0 {
            close_kind(slot.take());
        }
    }
    // A creator channel with a queued message wakes WAIT_EVENT,
    // as does a completed device reply for a waiting caller and
    // a queued device request for the serving driver.
    pub fn ipc_pending(&self) -> bool {
        self.0.iter().any(|slot| match slot {
            Some(Kind::Ipc {
                channel,
                creator: true,
            }) => channel.pending(),
            Some(Kind::Driver {
                device,
                pending: Some(id),
                ..
            }) => device.ready(*id),
            Some(Kind::Registration { device }) => device.queued(),
            _ => false,
        })
    }
    fn alloc(&mut self, kind: Kind) -> (u64, u64, u64) {
        let Some(i) = self.0.iter().position(Option::is_none) else {
            return (TOO_MANY_FILES, 0, 0);
        };
        self.0[i] = Some(kind);
        (i as u64 + 3, 0, 0)
    }
    fn close(&mut self, fd: u64) -> (u64, u64, u64) {
        let Some(slot) = fd.checked_sub(3).and_then(|i| self.0.get_mut(i as usize)) else {
            return (BAD_FD, 0, 0);
        };
        if slot.is_none() {
            return (BAD_FD, 0, 0);
        }
        close_kind(slot.take());
        (0, 0, 0)
    }
    fn slot(&mut self, fd: u64) -> Option<&mut Kind> {
        self.0.get_mut(fd.checked_sub(3)? as usize)?.as_mut()
    }
    pub fn io(&mut self, op: u64, a: u64, b: u64, c: u64, caller: Caller) -> (u64, u64, u64) {
        let Caller { pid, image, driver } = caller;
        match op {
            FILE_OPEN => self.open(a, b, pid),
            FILE_READ => self.read(a, b, c, pid),
            FILE_WRITE => self.write(a, b, c, pid),
            FILE_IOCTL => self.ioctl(a, b, c, pid),
            // FILE_CLOSE and IPC_CLOSE share the descriptor table,
            // so either closes either kind of fd.
            FILE_CLOSE | IPC_CLOSE => self.close(a),
            IPC_CREATE | IPC_OPEN => self.ipc_open(op, a, b, pid),
            IPC_SEND => match self.slot(a) {
                // The creator PID rides back in RDX so the caller
                // can wake it after releasing the scheduler lock.
                Some(Kind::Ipc { channel, .. }) => {
                    let creator = channel.creator();
                    (channel.send(pid, image, b), creator, 0)
                }
                Some(_) => (INVALID, 0, 0),
                None => (BAD_FD, 0, 0),
            },
            IPC_RECEIVE => match self.slot(a) {
                Some(Kind::Ipc {
                    channel,
                    creator: true,
                }) => match channel.receive() {
                    Some((from, from_image, value)) => (0, from | from_image << 32, value),
                    None => (AGAIN, 0, 0),
                },
                Some(Kind::Ipc { .. }) => (DENIED, 0, 0),
                Some(_) => (INVALID, 0, 0),
                None => (BAD_FD, 0, 0),
            },
            DIR_READ => self.dir_read(a, b, c),
            FILE_INFO => match self.slot(a) {
                Some(Kind::File { data, .. }) => (0, FILE_KIND_FILE, data.len() as u64),
                Some(Kind::Dir { .. }) => (0, FILE_KIND_DIR, 0),
                Some(Kind::Device(_)) => (0, FILE_KIND_DEVICE, 0),
                Some(Kind::Klog { .. }) => (0, FILE_KIND_DEVICE, crate::debug::klog_len()),
                Some(Kind::Driver { .. }) => (0, FILE_KIND_DEVICE, 0),
                Some(Kind::Registration { .. }) => (0, FILE_KIND_DEVICE, 0),
                Some(Kind::Ipc { .. }) => (0, FILE_KIND_IPC, 0),
                None => (BAD_FD, 0, 0),
            },
            KDM_REGISTER_DEVICE => self.register_device(a, b, c, pid, driver),
            KDM_DEVICE_REQUEST => self.device_request(a, b, c, pid),
            // The caller PID rides back in RDX so dispatch can wake
            // it after releasing the scheduler lock.
            KDM_DEVICE_REPLY => self.device_reply(a, b, c, pid),
            INPUT_NEXT_FD => {
                if pid != DESKTOP {
                    return (DENIED, 0, 0);
                }
                let Some(event) = input::front() else {
                    return (AGAIN, 0, 0);
                };
                let device = if matches!(event, Event::Mouse { .. }) {
                    Device::Mouse
                } else {
                    Device::Keyboard
                };
                let fd = self
                    .0
                    .iter()
                    .position(|s| matches!(s, Some(Kind::Device(d)) if *d == device))
                    .map_or(BAD_FD, |i| 3 + i as u64);
                (fd, 0, 0)
            }
            _ => (UNKNOWN, 0, 0),
        }
    }
    fn open(&mut self, ptr: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        let mut raw = [0; PATH_MAX];
        let Some(raw) = user::copy_bytes(ptr, len, &mut raw) else {
            return (INVALID, 0, 0);
        };
        let mut path = [0; PATH_MAX];
        let Some(len) = normalize(raw, &mut path) else {
            return (INVALID, 0, 0);
        };
        let path = &path[..len];
        let kind = if path == b"dev/input/mouse" || path == b"dev/input/keyboard" {
            if pid != DESKTOP {
                return (DENIED, 0, 0);
            }
            Kind::Device(if path == b"dev/input/mouse" {
                Device::Mouse
            } else {
                Device::Keyboard
            })
        } else if path == b"dev/null" {
            Kind::Device(Device::Null)
        } else if path == b"dev/zero" {
            Kind::Device(Device::Zero)
        } else if path == b"dev/klog" {
            Kind::Klog {
                offset: crate::debug::klog_start(),
            }
        } else if let Some(device) = path.strip_prefix(b"dev/").and_then(device::lookup) {
            let handle = device.open_handle();
            Kind::Driver {
                device,
                handle,
                pending: None,
            }
        } else if let Some(entry) = entries().find(|e| e.name == path) {
            Kind::File {
                data: entry.data,
                offset: 0,
            }
        } else if is_dir(path) {
            if len > 64 {
                return (INVALID, 0, 0);
            }
            let mut stored = [0; 64];
            stored[..len].copy_from_slice(path);
            Kind::Dir {
                path: stored,
                len,
                next: 0,
            }
        } else {
            return (NOT_FOUND, 0, 0);
        };
        self.alloc(kind)
    }
    fn ipc_open(&mut self, op: u64, ptr: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        let mut raw = [0; IPC_NAME_MAX];
        let Some(name) = user::copy_bytes(ptr, len, &mut raw) else {
            return (INVALID, 0, 0);
        };
        // Check for a free descriptor before registering a name,
        // so a full table cannot leave an orphan channel behind.
        if self.0.iter().all(Option::is_some) {
            return (TOO_MANY_FILES, 0, 0);
        }
        let created = op == IPC_CREATE;
        let channel = if created {
            ipc::create(name, pid)
        } else {
            ipc::open(name)
        };
        match channel {
            Ok(channel) => self.alloc(Kind::Ipc {
                channel,
                creator: created,
            }),
            Err(error) => (error, 0, 0),
        }
    }

    // Submit or poll one driver request on an open device fd.
    // The first call queues the request and returns AGAIN;
    // repeating the call returns the reply once it lands. The
    // runtime wrappers wait and retry, so callers see a blocking
    // operation. Returns the result code, reply data, and the
    // driver PID to wake when a request was just queued (the
    // scheduler lock is held here, so dispatch does the wake).
    fn driver_op(
        &mut self,
        fd: u64,
        op: u64,
        arg: u64,
        data: Vec<u8>,
        pid: u64,
    ) -> (u64, Vec<u8>, u64) {
        let Some(Kind::Driver {
            device,
            handle,
            pending,
        }) = self.slot(fd)
        else {
            return (BAD_FD, Vec::new(), 0);
        };
        if let Some(id) = *pending {
            return match device.poll(id) {
                Some((result, data)) => {
                    *pending = None;
                    (result, data, 0)
                }
                None => (AGAIN, Vec::new(), 0),
            };
        }
        if device.is_closed() {
            return (NOT_FOUND, Vec::new(), 0);
        }
        match device.submit(*handle, op, arg, data, pid) {
            Ok(id) => {
                *pending = Some(id);
                (AGAIN, Vec::new(), device.owner())
            }
            Err(error) => (error, Vec::new(), 0),
        }
    }
    // RDX may point at a KDM_DEVICE_NAME_MAX byte buffer that
    // receives the assigned name, which is how an auto-numbered
    // registration ("rtc#") learns it became rtc0. The assigned
    // name length returns in RDX. A zero RDX skips the copy.
    fn register_device(
        &mut self,
        ptr: u64,
        len: u64,
        out: u64,
        pid: u64,
        driver: bool,
    ) -> (u64, u64, u64) {
        let mut raw = [0; KDM_DEVICE_NAME_MAX];
        let Some(name) = user::copy_bytes(ptr, len, &mut raw) else {
            return (INVALID, 0, 0);
        };
        // Permission first, so a non-driver gets DENIED whatever
        // RDX happens to hold. Then validate the out buffer
        // before registering, so a bad pointer cannot leave a
        // node behind.
        if pid != INIT_PID && !driver {
            return (DENIED, 0, 0);
        }
        if out != 0 && !user::writable(out, KDM_DEVICE_NAME_MAX as u64) {
            return (INVALID, 0, 0);
        }
        if self.0.iter().all(Option::is_some) {
            return (TOO_MANY_FILES, 0, 0);
        }
        match device::register(name, pid, driver) {
            Ok(device) => {
                let assigned = device.name().len() as u64;
                if out != 0 && !user::write_bytes(out, device.name().as_bytes()) {
                    device.unregister();
                    return (INVALID, 0, 0);
                }
                let (fd, _, _) = self.alloc(Kind::Registration { device });
                (fd, assigned, 0)
            }
            Err(error) => (error, 0, 0),
        }
    }
    // Take the next queued request on a registration fd. The
    // payload lands in the driver buffer; a buffer too small for
    // it leaves the request queued and returns INVALID.
    fn device_request(&mut self, fd: u64, buf: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        let Some(Kind::Registration { device }) = self.slot(fd) else {
            return if self.slot(fd).is_some() {
                (INVALID, 0, 0)
            } else {
                (BAD_FD, 0, 0)
            };
        };
        if device.owner() != pid {
            return (DENIED, 0, 0);
        }
        let device = device.clone();
        // Peek by taking; an undersized buffer requeues through
        // a fresh submit is wrong, so check capacity first via
        // the queued payload length.
        let Some(request) = device.take() else {
            return (AGAIN, 0, 0);
        };
        if request.data.len() as u64 > len || !user::write_bytes(buf, &request.data) {
            // The request is already taken; failing it keeps the
            // caller from waiting on a driver bug.
            let _ = device.reply(request.id, INVALID, Vec::new());
            return (INVALID, 0, 0);
        }
        (request.id, request.op | request.handle << 8, request.arg)
    }
    fn device_reply(&mut self, id: u64, buf: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        // The reply may target any device this process registered;
        // find it through the registration fds.
        let devices: Vec<Arc<DriverDevice>> = self
            .0
            .iter()
            .filter_map(|slot| match slot {
                Some(Kind::Registration { device }) if device.owner() == pid => {
                    Some(device.clone())
                }
                _ => None,
            })
            .collect();
        if devices.is_empty() {
            return (DENIED, 0, 0);
        }
        let mut raw = alloc::vec![0; KDM_DEVICE_MAX + 8];
        let Some(bytes) = user::copy_bytes(buf, len, &mut raw) else {
            return (INVALID, 0, 0);
        };
        if bytes.len() < 8 {
            return (INVALID, 0, 0);
        }
        let result = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let data = bytes[8..].to_vec();
        for device in &devices {
            if let Ok(caller) = device.reply(id, result, data.clone()) {
                return (0, caller, 0);
            }
        }
        (NOT_FOUND, 0, 0)
    }
    fn read(&mut self, fd: u64, buf: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        if matches!(self.slot(fd), Some(Kind::Driver { .. })) {
            let capacity = len.min(KDM_DEVICE_MAX as u64);
            if capacity > 0 && !user::writable(buf, capacity) {
                return (INVALID, 0, 0);
            }
            let (result, data, wake) = self.driver_op(fd, KDM_OP_READ, capacity, Vec::new(), pid);
            if result == AGAIN {
                return (AGAIN, wake, 0);
            }
            if result > KDM_DEVICE_MAX as u64 {
                return (result, 0, 0);
            }
            let count = (result as usize).min(data.len());
            if user::write_bytes(buf, &data[..count]) {
                return (count as u64, 0, 0);
            }
            return (INVALID, 0, 0);
        }
        let Some(kind) = self.slot(fd) else {
            return (BAD_FD, 0, 0);
        };
        match kind {
            Kind::Dir { .. } => (IS_DIRECTORY, 0, 0),
            Kind::Ipc { .. } => (INVALID, 0, 0),
            Kind::Registration { .. } => (INVALID, 0, 0),
            Kind::Driver { .. } => unreachable!(),
            Kind::Klog { offset } => {
                let count = (len as usize).min(64 * 1024);
                if count == 0 {
                    return (0, 0, 0);
                }
                if !user::writable(buf, count as u64) {
                    return (INVALID, 0, 0);
                }
                let mut chunk = alloc::vec![0; count];
                let read = crate::debug::klog_read(offset, &mut chunk);
                if read == 0 || user::write_bytes(buf, &chunk[..read]) {
                    (read as u64, 0, 0)
                } else {
                    (INVALID, 0, 0)
                }
            }
            Kind::Device(Device::Null) => (0, 0, 0),
            Kind::Device(Device::Zero) => {
                let count = (len as usize).min(64 * 1024);
                if count == 0 {
                    return (0, 0, 0);
                }
                if !user::writable(buf, count as u64) {
                    return (INVALID, 0, 0);
                }
                let zeros = [0; 4096];
                let mut done = 0;
                while done < count {
                    let step = (count - done).min(zeros.len());
                    assert!(user::write_bytes(buf + done as u64, &zeros[..step]));
                    done += step;
                }
                (count as u64, 0, 0)
            }
            Kind::Device(device) => {
                if len < 8 {
                    return (INVALID, 0, 0);
                }
                let Some(event) = input::take(*device == Device::Mouse) else {
                    return (AGAIN, 0, 0);
                };
                // One fixed 8-byte record: kind 1 = key (code u16 LE,
                // down flag), kind 2 = mouse (dx, dy i16 LE, buttons).
                let mut record = [0; 8];
                match event {
                    Event::Key { code, down } => {
                        record[0] = 1;
                        record[1..3].copy_from_slice(&code.to_le_bytes());
                        record[3] = down as u8;
                    }
                    Event::Mouse { dx, dy, buttons } => {
                        record[0] = 2;
                        record[1..3].copy_from_slice(&dx.to_le_bytes());
                        record[3..5].copy_from_slice(&dy.to_le_bytes());
                        record[5] = buttons;
                    }
                }
                if user::write_bytes(buf, &record) {
                    (8, 0, 0)
                } else {
                    (INVALID, 0, 0)
                }
            }
            Kind::File { data, offset } => {
                let count = (data.len() - *offset).min(len as usize).min(64 * 1024);
                if count == 0 {
                    return (0, 0, 0);
                }
                if !user::write_bytes(buf, &data[*offset..*offset + count]) {
                    return (INVALID, 0, 0);
                }
                *offset += count;
                (count as u64, 0, 0)
            }
        }
    }
    fn write(&mut self, fd: u64, buf: u64, len: u64, pid: u64) -> (u64, u64, u64) {
        if matches!(self.slot(fd), Some(Kind::Driver { .. })) {
            // On a poll repeat the buffer is not read again; the
            // submitted payload already sits in the kernel.
            let pending = matches!(
                self.slot(fd),
                Some(Kind::Driver {
                    pending: Some(_),
                    ..
                })
            );
            let data = if pending {
                Vec::new()
            } else {
                let count = len.min(KDM_DEVICE_MAX as u64);
                let mut raw = alloc::vec![0; KDM_DEVICE_MAX];
                match user::copy_bytes(buf, count, &mut raw) {
                    Some(bytes) => bytes.to_vec(),
                    None if count == 0 => Vec::new(),
                    None => return (INVALID, 0, 0),
                }
            };
            let arg = data.len() as u64;
            let (result, _, wake) = self.driver_op(fd, KDM_OP_WRITE, arg, data, pid);
            return (result, wake, 0);
        }
        let Some(kind) = self.slot(fd) else {
            return (BAD_FD, 0, 0);
        };
        match kind {
            Kind::Dir { .. } => (IS_DIRECTORY, 0, 0),
            Kind::File { .. } => (READ_ONLY, 0, 0),
            Kind::Ipc { .. } => (INVALID, 0, 0),
            Kind::Registration { .. } => (INVALID, 0, 0),
            Kind::Driver { .. } => unreachable!(),
            // Input devices are read-only; the sink devices discard
            // the bytes after the range is validated readable.
            Kind::Klog { .. } => (READ_ONLY, 0, 0),
            Kind::Device(Device::Mouse | Device::Keyboard) => (DENIED, 0, 0),
            Kind::Device(Device::Null | Device::Zero) => {
                let count = len.min(64 * 1024);
                if user::readable(buf, count) {
                    (count, 0, 0)
                } else {
                    (INVALID, 0, 0)
                }
            }
        }
    }
    fn ioctl(&mut self, fd: u64, request: u64, arg: u64, pid: u64) -> (u64, u64, u64) {
        // IOCTL_INFO is the generic request every fd answers, the
        // same kind and size FILE_INFO reports. On a driver node
        // every other request forwards to the driver, whose reply
        // data carries the two return values. Anywhere else an
        // unknown request is INVALID rather than silently ignored.
        if request != IOCTL_INFO && matches!(self.slot(fd), Some(Kind::Driver { .. })) {
            let (result, data, wake) =
                self.driver_op(fd, KDM_OP_IOCTL, request, arg.to_le_bytes().to_vec(), pid);
            if result != 0 {
                return (result, wake, 0);
            }
            let mut values = [0u64; 2];
            for (i, value) in values.iter_mut().enumerate() {
                if let Some(bytes) = data.get(i * 8..i * 8 + 8) {
                    *value = u64::from_le_bytes(bytes.try_into().unwrap());
                }
            }
            return (0, values[0], values[1]);
        }
        let Some(kind) = self.slot(fd) else {
            return (BAD_FD, 0, 0);
        };
        if request != IOCTL_INFO {
            return (INVALID, 0, 0);
        }
        match kind {
            Kind::File { data, .. } => (0, FILE_KIND_FILE, data.len() as u64),
            Kind::Dir { .. } => (0, FILE_KIND_DIR, 0),
            Kind::Device(_) => (0, FILE_KIND_DEVICE, 0),
            Kind::Klog { .. } => (0, FILE_KIND_DEVICE, crate::debug::klog_len()),
            Kind::Driver { .. } => (0, FILE_KIND_DEVICE, 0),
            Kind::Registration { .. } => (0, FILE_KIND_DEVICE, 0),
            Kind::Ipc { .. } => (0, FILE_KIND_IPC, 0),
        }
    }
    fn dir_read(&mut self, fd: u64, buf: u64, len: u64) -> (u64, u64, u64) {
        let Some(Kind::Dir {
            path,
            len: plen,
            next,
        }) = self.slot(fd)
        else {
            return if self.slot(fd).is_some() {
                (NOT_DIRECTORY, 0, 0)
            } else {
                (BAD_FD, 0, 0)
            };
        };
        let dir = &path[..*plen];
        let Some((name, kind, size)) = child(dir, *next) else {
            return (0, 0, 0);
        };
        if name.len() as u64 > len || !user::write_bytes(buf, &name) {
            return (INVALID, 0, 0);
        }
        *next += 1;
        (name.len() as u64, kind, size)
    }
}

fn close_kind(kind: Option<Kind>) {
    match kind {
        Some(Kind::Ipc {
            channel,
            creator: true,
        }) => channel.close(),
        // Closing the registration removes the node and fails
        // every pending request with NOT_FOUND.
        Some(Kind::Registration { device }) => device.unregister(),
        // Tell the driver the opener went away, and drop any
        // request still in flight on this fd.
        Some(Kind::Driver {
            device,
            handle,
            pending,
        }) => {
            if let Some(id) = pending {
                device.cancel(id);
            }
            let _ = device.submit(handle, KDM_OP_CLOSE, 0, Vec::new(), 0);
        }
        _ => {}
    }
}

fn is_dir(path: &[u8]) -> bool {
    path.is_empty()
        || path == b"dev"
        || path == b"dev/input"
        || entries().any(|e| {
            e.name.len() > path.len() && &e.name[..path.len()] == path && e.name[path.len()] == b'/'
        })
        // A registered node's parent directories exist as long
        // as the node does: /dev/audio for audio/card0d1p.
        || path.strip_prefix(b"dev/").is_some_and(|dir| {
            device::names().iter().any(|name| {
                name.len() > dir.len()
                    && &name.as_bytes()[..dir.len()] == dir
                    && name.as_bytes()[dir.len()] == b'/'
            })
        })
}
// The nth child of a directory: virtual /dev entries and
// driver-registered nodes first, then the archive-derived
// children in archive order, deduplicated.
fn child(dir: &[u8], n: usize) -> Option<(Vec<u8>, u64, u64)> {
    let virtuals: &[(&[u8], u64)] = match dir {
        b"" => &[(b"dev", FILE_KIND_DIR)],
        b"dev" => &[
            (b"input", FILE_KIND_DIR),
            (b"null", FILE_KIND_DEVICE),
            (b"zero", FILE_KIND_DEVICE),
            (b"klog", FILE_KIND_DEVICE),
        ],
        b"dev/input" => &[
            (b"mouse", FILE_KIND_DEVICE),
            (b"keyboard", FILE_KIND_DEVICE),
        ],
        _ => &[],
    };
    if let Some((name, kind)) = virtuals.get(n) {
        return Some((name.to_vec(), *kind, 0));
    }
    let mut index = virtuals.len();
    let mut seen: Vec<Vec<u8>> = virtuals.iter().map(|(name, _)| name.to_vec()).collect();
    // Registered nodes live under /dev; a nested name contributes
    // its first component here and the node itself deeper down.
    if dir == b"dev" || dir.starts_with(b"dev/") {
        let prefix = if dir == b"dev" { &b""[..] } else { &dir[4..] };
        for name in device::names() {
            let rest = if prefix.is_empty() {
                name.as_bytes()
            } else {
                let Some(rest) = name.as_bytes().strip_prefix(prefix) else {
                    continue;
                };
                let Some(rest) = rest.strip_prefix(b"/") else {
                    continue;
                };
                rest
            };
            let (child_name, kind) = match rest.iter().position(|b| *b == b'/') {
                Some(slash) => (&rest[..slash], FILE_KIND_DIR),
                None => (rest, FILE_KIND_DEVICE),
            };
            if seen.iter().any(|v| v == child_name) {
                continue;
            }
            seen.push(child_name.to_vec());
            if index == n {
                return Some((child_name.to_vec(), kind, 0));
            }
            index += 1;
        }
    }
    for entry in entries() {
        let Some(rest) = relative(entry.name, dir) else {
            continue;
        };
        let (name, kind, size) = match rest.iter().position(|b| *b == b'/') {
            Some(slash) => (&rest[..slash], FILE_KIND_DIR, 0),
            None => (rest, FILE_KIND_FILE, entry.data.len() as u64),
        };
        if seen.iter().any(|v| v == name) {
            continue;
        }
        seen.push(name.to_vec());
        if index == n {
            return Some((name.to_vec(), kind, size));
        }
        index += 1;
    }
    None
}
fn relative<'a>(name: &'a [u8], dir: &[u8]) -> Option<&'a [u8]> {
    if dir.is_empty() {
        return Some(name);
    }
    name.strip_prefix(dir)?.strip_prefix(b"/")
}
