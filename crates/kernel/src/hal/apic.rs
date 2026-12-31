use super::acpi::Platform;
use crate::{
    arch::{
        self, Port,
        paging::{DEVICE, Tables},
    },
    interrupt,
    memory::Frames,
};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use kazuos_boot_protocol::PAGE;

static BASE: AtomicU64 = AtomicU64::new(0);
// Kept after init so a KDM driver claim can route or mask an IRQ
// long after boot; the MADT facts do not change at runtime.
static PLATFORM: crate::bsp::Cell<Option<Platform>> = crate::bsp::Cell::new(None);
const MASK: u32 = 1 << 16;

fn map(base: u64, pt: &mut Tables, frames: &mut Frames) {
    assert!(
        (PAGE..1 << 47).contains(&base)
            && base.is_multiple_of(PAGE)
            && pt.translate(base).is_none(),
        "bad APIC base"
    );
    // Only validated, page-aligned APIC apertures absent from the RAM map.
    unsafe { pt.map(frames, base, base, DEVICE, false) }
}
fn mmio(base: u64, offset: u64) -> *mut u32 {
    assert!(base != 0 && offset < PAGE && offset % 4 == 0);
    (base + offset) as *mut u32
}
pub(super) fn write(offset: u64, value: u32) {
    // The LAPIC aperture is permanently mapped UC before interrupts are enabled.
    unsafe { mmio(BASE.load(Relaxed), offset).write_volatile(value) }
}
pub(super) fn read(offset: u64) -> u32 {
    unsafe { mmio(BASE.load(Relaxed), offset).read_volatile() }
}
pub fn eoi() {
    write(0xb0, 0)
}

pub fn route_irq(irq: u8, vector: u8) -> Result<(), &'static str> {
    PLATFORM.with(|platform| match platform {
        Some(p) => route(p, irq, vector),
        None => Err("APIC not initialized"),
    })
}
// Mask one IRQ input again, for KDM claim release. The vector
// stays programmed; a later claim routes it afresh.
pub fn mask_irq(irq: u8) {
    PLATFORM.with(|platform| {
        let Some(p) = platform else { return };
        let (_, gsi, _) =
            p.overrides
                .iter()
                .copied()
                .find(|t| t.0 == irq)
                .unwrap_or((irq, irq.into(), 0));
        for &(base, start) in &p.io {
            let Some(pin) = gsi.checked_sub(start) else {
                continue;
            };
            let select = mmio(base.into(), 0);
            let window = mmio(base.into(), 16);
            // The BSP exclusively owns the selector/window pair
            // with IRQs masked, as in route.
            unsafe {
                select.write_volatile(1);
                if pin > (window.read_volatile() >> 16) & 255 {
                    continue;
                }
                select.write_volatile(0x10 + pin * 2);
                window.write_volatile(window.read_volatile() | MASK);
            }
            return;
        }
    })
}
pub fn route(p: &Platform, irq: u8, vector: u8) -> Result<(), &'static str> {
    assert!(!arch::interrupts::are_enabled());
    let (_, gsi, flags) =
        p.overrides
            .iter()
            .copied()
            .find(|t| t.0 == irq)
            .unwrap_or((irq, irq.into(), 0));
    if flags & 3 == 2 || flags & 12 == 8 {
        return Err("invalid MADT IRQ flags");
    }
    let polarity = if flags & 3 == 3 { 1 << 13 } else { 0 };
    let trigger = if flags & 12 == 12 { 1 << 15 } else { 0 };
    for &(base, start) in &p.io {
        let Some(pin) = gsi.checked_sub(start) else {
            continue;
        };
        let select = mmio(base.into(), 0);
        let window = mmio(base.into(), 16);
        // IRQ delivery is masked until destination and vector have both been set.
        unsafe {
            select.write_volatile(1);
            if pin > (window.read_volatile() >> 16) & 255 {
                continue;
            }
            let low = 0x10 + pin * 2;
            select.write_volatile(low);
            if window.read_volatile() & MASK == 0 {
                return Err("IRQ already routed");
            }
            select.write_volatile(low + 1);
            window.write_volatile(read(0x20) & 0xff00_0000);
            select.write_volatile(low);
            window.write_volatile(polarity | trigger | u32::from(vector));
        }
        return Ok(());
    }
    Err("no matching IOAPIC")
}

pub fn init(p: &Platform, pt: &mut Tables, frames: &mut Frames) {
    assert!(!arch::interrupts::are_enabled());
    assert_eq!(arch::apic_base(), p.lapic, "MADT/MSR APIC mismatch");
    if p.legacy_pic {
        // Mask both 8259 chips before switching interrupt delivery to APIC.
        unsafe {
            Port::<u8>::new(0x21).write(0xff);
            Port::<u8>::new(0xa1).write(0xff)
        }
    }
    map(p.lapic, pt, frames);
    BASE.store(p.lapic, Relaxed);
    PLATFORM.with(|platform| *platform = Some(p.clone()));
    write(0x80, 0);
    write(0x320, MASK);
    write(0x350, MASK);
    write(0x360, MASK);
    write(0x370, MASK);
    write(0xf0, 0x100 | interrupt::SPURIOUS as u32);
    for &(address, gsi) in &p.io {
        let base = address as u64;
        map(base, pt, frames);
        let select = mmio(base, 0);
        let window = mmio(base, 16);
        // The BSP exclusively owns the selector/window pair with IRQs masked.
        unsafe {
            select.write_volatile(1);
            let last = (window.read_volatile() >> 16) & 255;
            assert!(last < 120, "invalid IOAPIC version");
            for pin in 0..=last {
                select.write_volatile(0x10 + pin * 2);
                window.write_volatile(window.read_volatile() | MASK);
            }
            log!("INFO", "IOAPIC GSI base={gsi} pins={} masked", last + 1);
        }
    }
}
