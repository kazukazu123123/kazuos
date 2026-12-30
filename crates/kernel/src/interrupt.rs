use core::sync::atomic::{AtomicPtr, Ordering};
type Handler = fn();
static HANDLERS: [AtomicPtr<Handler>; 256] = [const { AtomicPtr::new(core::ptr::null_mut()) }; 256];
pub const SPURIOUS: u8 = 255;

pub fn register(handler: &'static Handler) -> u8 {
    let ptr = core::ptr::from_ref(handler).cast_mut();
    for vector in 48..SPURIOUS {
        if vector == 0x80 {
            continue;
        }
        if HANDLERS[vector as usize]
            .compare_exchange(
                core::ptr::null_mut(),
                ptr,
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_ok()
        {
            return vector;
        }
    }
    panic!("no interrupt vectors available")
}

pub fn handle(vector: u8) -> bool {
    if vector == SPURIOUS {
        return true;
    }
    // Only immutable static handler slots are published by register.
    let Some(handler) = (unsafe { HANDLERS[vector as usize].load(Ordering::Acquire).as_ref() })
    else {
        return false;
    };
    handler();
    crate::hal::apic::eoi();
    true
}
