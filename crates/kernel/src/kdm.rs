// KazuOS Driver Module (KDM): the mechanism by which a Ring 3
// driver claims hardware from the kernel. A claim is exclusive:
// while it stands, only the claiming process may use the ports,
// receive the IRQ, or see the MMIO mapping, and the claim is
// released when the process exits. Only images in
// KDM_DRIVER_IMAGES may claim anything; ordinary apps and the
// compositor get DENIED, so a window app can never touch hardware
// directly. Port I/O stays kernel-mediated (no IOPB is granted),
// which keeps every access checked against the claimed ranges.
//
// There is no catalog driver yet: init is the bootstrap driver
// and exercises the mechanism against the RTC ports in its
// selftest. PS/2 stays a kernel driver; a future USB or audio
// driver is a catalog image added to the allowlist, claiming its
// BAR MMIO and IRQ here and registering its device node for apps.
use crate::{arch::Port, bsp::Cell, interrupt};
use alloc::vec::Vec;
use kazuos_abi::*;

struct Claim {
    pid: u64,
    kind: u64,
    base: u64,
    len: u64,
    // MMIO only: the user address the range was mapped at.
    va: u64,
    // IRQ only: one interrupt arrived and has not been taken yet.
    pending: bool,
}
static CLAIMS: Cell<Vec<Claim>> = Cell::new(Vec::new());

fn allowed(image: u64) -> bool {
    KDM_DRIVER_IMAGES.contains(&(image as usize))
}
// Port ranges the kernel itself owns. Claiming any overlap is
// DENIED, so a driver cannot take the PIC, PIT, PS/2 controller,
// DMA, COM1, PCI configuration ports, or the A20 gate away from
// the kernel. The RTC ports (0x70/0x71) are deliberately absent:
// they are the sample claim.
const RESERVED_PORTS: &[(u64, u64)] = &[
    (0x00, 0x10),
    (0x20, 0x02),
    (0x40, 0x04),
    (0x60, 0x01),
    (0x64, 0x01),
    (0x80, 0x10),
    (0x92, 0x01),
    (0xa0, 0x02),
    (0xc0, 0x20),
    (0x3f8, 0x08),
    (0xcf8, 0x08),
];
fn overlaps(a: u64, a_len: u64, b: u64, b_len: u64) -> bool {
    a < b + b_len && b < a + a_len
}

// One handler per claimable IRQ line. The interrupt registry
// takes plain function pointers, so the line number is baked in.
macro_rules! handlers {
    ($($name:ident => $n:literal),* $(,)?) => {
        $(fn $name() { irq_fired($n); })*
        static HANDLERS: [fn(); 24] = [$($name),*];
    };
}
handlers! {
    irq0 => 0, irq1 => 1, irq2 => 2, irq3 => 3, irq4 => 4, irq5 => 5,
    irq6 => 6, irq7 => 7, irq8 => 8, irq9 => 9, irq10 => 10, irq11 => 11,
    irq12 => 12, irq13 => 13, irq14 => 14, irq15 => 15, irq16 => 16,
    irq17 => 17, irq18 => 18, irq19 => 19, irq20 => 20, irq21 => 21,
    irq22 => 22, irq23 => 23
}
fn irq_fired(irq: u64) {
    let owner = CLAIMS.with(|claims| {
        claims
            .iter_mut()
            .find(|c| c.kind == KDM_IRQ && c.base == irq)
            .map(|c| {
                c.pending = true;
                c.pid
            })
    });
    if let Some(pid) = owner {
        crate::scheduler::wake_pid(pid);
    }
}
// A pending claimed IRQ wakes WAIT_EVENT like a queued IPC
// message, so a driver sleeps there and then takes it.
pub fn pending(pid: u64) -> bool {
    CLAIMS.with(|claims| {
        claims
            .iter()
            .any(|c| c.pid == pid && c.kind == KDM_IRQ && c.pending)
    })
}

pub fn claim(pid: u64, image: u64, kind: u64, base: u64, len: u64) -> (u64, u64) {
    if !allowed(image) {
        return (DENIED, 0);
    }
    match kind {
        KDM_PORTS => {
            if len == 0 || len > 256 || base + len > 0x1_0000 {
                return (INVALID, 0);
            }
            if RESERVED_PORTS
                .iter()
                .any(|&(at, count)| overlaps(base, len, at, count))
            {
                return (DENIED, 0);
            }
        }
        KDM_IRQ => {
            // IRQ 0 is the legacy timer line, 1 and 12 are the
            // kernel PS/2 driver, 2 is the cascade. The rest are
            // claimable IOAPIC inputs.
            if base >= 24 || matches!(base, 0 | 1 | 2 | 12) || len != 0 {
                return (DENIED, 0);
            }
        }
        KDM_MMIO => {
            // Page-aligned device apertures only, at most 16 MiB,
            // never low memory and never the APIC apertures.
            if base < 16 << 20
                || !base.is_multiple_of(4096)
                || len == 0
                || len > 16 << 20
                || overlaps(base, len, 0xfec0_0000, 0x40_0000)
            {
                return (INVALID, 0);
            }
        }
        _ => return (INVALID, 0),
    }
    let taken = CLAIMS.with(|claims| {
        claims
            .iter()
            .any(|c| c.kind == kind && overlaps(base, len.max(1), c.base, c.len.max(1)))
    });
    if taken {
        return (ALREADY_EXISTS, 0);
    }
    // Side effects after the registry checks: route the IRQ or
    // map the MMIO range. A failure here leaves no claim behind.
    let mut va = 0;
    match kind {
        KDM_IRQ => {
            let vector = interrupt::register(&HANDLERS[base as usize]);
            if crate::hal::apic::route_irq(base as u8, vector).is_err() {
                return (AGAIN, 0);
            }
        }
        KDM_MMIO => match crate::arch::paging::user::mmio_map(base, len.div_ceil(4096)) {
            Ok(at) => va = at,
            Err(error) => return (error, 0),
        },
        _ => {}
    }
    CLAIMS.with(|claims| {
        claims.push(Claim {
            pid,
            kind,
            base,
            len,
            va,
            pending: false,
        })
    });
    log!(
        "INFO",
        "kdm: pid={pid} claimed kind={kind} base={base:#x} len={len:#x}"
    );
    (0, va)
}

fn unclaim(claim: &Claim, unmap: bool) {
    match claim.kind {
        KDM_IRQ => crate::hal::apic::mask_irq(claim.base as u8),
        KDM_MMIO if unmap => {
            let _ = crate::arch::paging::user::mmio_unmap(claim.va, claim.len.div_ceil(4096));
        }
        _ => {}
    }
}
pub fn release(pid: u64, image: u64, kind: u64, base: u64, len: u64) -> u64 {
    if !allowed(image) {
        return DENIED;
    }
    let claim = CLAIMS.with(|claims| {
        let pos = claims
            .iter()
            .position(|c| c.pid == pid && c.kind == kind && c.base == base && c.len == len)?;
        Some(claims.swap_remove(pos))
    });
    match claim {
        Some(claim) => {
            unclaim(&claim, true);
            0
        }
        None => NOT_FOUND,
    }
}
// Release everything a dying process claimed. `unmap` is true
// only while the caller's own CR3 is still active; after a forced
// stop the mappings die with the address space instead.
pub fn release_all(pid: u64, unmap: bool) {
    let mine: Vec<Claim> = CLAIMS.with(|claims| {
        let mut mine = Vec::new();
        let mut i = 0;
        while i < claims.len() {
            if claims[i].pid == pid {
                mine.push(claims.swap_remove(i));
            } else {
                i += 1;
            }
        }
        mine
    });
    for claim in &mine {
        unclaim(claim, unmap);
    }
}

fn port_claimed(pid: u64, port: u64, width: u64) -> bool {
    CLAIMS.with(|claims| {
        claims.iter().any(|c| {
            c.pid == pid && c.kind == KDM_PORTS && port >= c.base && port + width <= c.base + c.len
        })
    })
}
pub fn port_read(pid: u64, image: u64, port: u64, width: u64) -> (u64, u64) {
    if !allowed(image) {
        return (DENIED, 0);
    }
    if !matches!(width, 1 | 2 | 4) || port + width > 0x1_0000 {
        return (INVALID, 0);
    }
    if !port_claimed(pid, port, width) {
        return (DENIED, 0);
    }
    // The claim check above is the permission; the port itself is
    // whatever device the driver claimed.
    let value = unsafe {
        match width {
            1 => u64::from(Port::<u8>::new(port as u16).read()),
            2 => u64::from(Port::<u16>::new(port as u16).read()),
            _ => u64::from(Port::<u32>::new(port as u16).read()),
        }
    };
    (0, value)
}
pub fn port_write(pid: u64, image: u64, port: u64, width: u64, value: u64) -> u64 {
    if !allowed(image) {
        return DENIED;
    }
    if !matches!(width, 1 | 2 | 4) || port + width > 0x1_0000 {
        return INVALID;
    }
    if !port_claimed(pid, port, width) {
        return DENIED;
    }
    unsafe {
        match width {
            1 => Port::<u8>::new(port as u16).write(value as u8),
            2 => Port::<u16>::new(port as u16).write(value as u16),
            _ => Port::<u32>::new(port as u16).write(value as u32),
        }
    }
    0
}
// Take one pending interrupt on a claimed IRQ. AGAIN means none
// has arrived yet; the driver waits in WAIT_EVENT, which a
// pending claimed IRQ wakes.
pub fn irq_wait(pid: u64, image: u64, irq: u64) -> u64 {
    if !allowed(image) {
        return DENIED;
    }
    CLAIMS.with(|claims| {
        let Some(claim) = claims
            .iter_mut()
            .find(|c| c.pid == pid && c.kind == KDM_IRQ && c.base == irq)
        else {
            return NOT_FOUND;
        };
        if claim.pending {
            claim.pending = false;
            0
        } else {
            AGAIN
        }
    })
}
