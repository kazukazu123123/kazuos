use super::{acpi::Platform, apic};
use crate::{arch::Port, interrupt, time};
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};

// ACPI PM timer frequency is specified by ACPI, not the virtual machine.
const PM_HZ: u64 = 3_579_545;
const PERIOD_HZ: u64 = 100;
const LVT: u64 = 0x320;
const INITIAL: u64 = 0x380;
const CURRENT: u64 = 0x390;
static PORT: AtomicU16 = AtomicU16::new(0);
static MASK: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU32 = AtomicU32::new(0);
static IRQS: AtomicU32 = AtomicU32::new(0);

pub(crate) fn sample() -> u32 {
    // FADT supplies a validated 32-bit system I/O PM timer register.
    (unsafe { Port::<u32>::new(PORT.load(Relaxed)).read() }) & MASK.load(Relaxed)
}
pub(crate) fn elapsed(start: u32, end: u32) -> u32 {
    end.wrapping_sub(start) & MASK.load(Relaxed)
}

fn tick() {
    let now = sample();
    let delta = elapsed(LAST.swap(now, Relaxed), now);
    time::advance(delta as u64 * 1_000_000_000 / PM_HZ);
    IRQS.fetch_add(1, Relaxed);
}

pub fn start(p: &Platform) {
    PORT.store(p.pm_port, Relaxed);
    MASK.store(p.pm_mask, Relaxed);
    let vector = interrupt::register(&(tick as fn()));
    apic::write(0x3e0, 3); // Divide by 16.
    apic::write(LVT, (1 << 16) | vector as u32);
    apic::write(INITIAL, u32::MAX);
    let t0 = sample();
    let c0 = apic::read(CURRENT);
    let mut dt = 0;
    for _ in 0..5_000_000 {
        dt = elapsed(t0, sample()) as u64;
        if dt >= PM_HZ / 50 {
            break;
        }
        core::hint::spin_loop();
    }
    let counts = c0
        .checked_sub(apic::read(CURRENT))
        .expect("APIC counter wrapped") as u64;
    assert!(
        (PM_HZ / 50..PM_HZ).contains(&dt) && counts > 0,
        "APIC/PM calibration timeout"
    );
    let period = u32::try_from(counts * PM_HZ / dt / PERIOD_HZ).expect("APIC frequency");
    assert_ne!(period, 0);
    log!(
        "INFO",
        "LAPIC timer vector={vector} calibrated counts={period} at {PERIOD_HZ} Hz"
    );
    LAST.store(sample(), Relaxed);
    apic::write(LVT, (1 << 17) | vector as u32);
    apic::write(INITIAL, period);
}

pub fn verify(p: &Platform) {
    let start = sample();
    let mut last = time::now_ns();
    let first = last;
    let initial = IRQS.load(Relaxed);
    // Bound the first interrupt check even when the APIC never wakes a halted CPU.
    for _ in 0..5_000_000 {
        let now = time::now_ns();
        assert!(now >= last);
        last = now;
        if IRQS.load(Relaxed).wrapping_sub(initial) >= 3 && now > first {
            log!(
                "INFO",
                "timer IRQs={} monotonic={} ns; BSP only ({} CPUs)",
                IRQS.load(Relaxed),
                now,
                p.cpus
            );
            return;
        }
        if elapsed(start, sample()) as u64 > PM_HZ {
            break;
        }
        core::hint::spin_loop();
    }
    panic!("no timer progress")
}
