use crate::arch::interrupts;
use core::cell::RefCell;

/// Single CPU only. Never yield, block or invoke a callback that may schedule in with().
pub struct Cell<T>(RefCell<T>);
// There is no parallel execution on the BSP. NMI and fatal handlers never borrow these cells.
unsafe impl<T: Send> Sync for Cell<T> {}
impl<T> Cell<T> {
    pub const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        interrupts::without_interrupts(|| f(&mut self.0.borrow_mut()))
    }
}
