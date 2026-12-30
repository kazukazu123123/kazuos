use crate::{arch::interrupts, bsp::Cell, scheduler};
use core::{
    cell::UnsafeCell,
    ops::{Deref, DerefMut},
};

pub struct Semaphore(Cell<usize>);
impl Semaphore {
    pub const fn new(count: usize) -> Self {
        Self(Cell::new(count))
    }
    fn key(&self) -> usize {
        core::ptr::from_ref(self) as usize
    }
    pub fn wait(&self) {
        interrupts::without_interrupts(|| {
            while !self.0.with(|n| {
                if *n == 0 {
                    return false;
                }
                *n -= 1;
                true
            }) {
                // No Cell borrow survives a switch. IRQs are masked across check and park.
                scheduler::park(self.key())
            }
        });
    }
    fn try_wait(&self) -> bool {
        self.0.with(|count| {
            if *count > 0 {
                *count -= 1;
                true
            } else {
                false
            }
        })
    }
    pub fn signal(&self) {
        interrupts::without_interrupts(|| {
            self.0
                .with(|n| *n = n.checked_add(1).expect("semaphore overflow"));
            scheduler::wake(self.key())
        });
    }
}

pub struct Mutex<T> {
    gate: Semaphore,
    data: UnsafeCell<T>,
}
// Only a guard holding the unique permit can access data.
unsafe impl<T: Send> Sync for Mutex<T> {}
pub struct Guard<'a, T>(&'a Mutex<T>, core::marker::PhantomData<*mut ()>);
impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self {
            gate: Semaphore::new(1),
            data: UnsafeCell::new(value),
        }
    }
    pub fn try_lock(&self) -> Option<Guard<'_, T>> {
        self.gate
            .try_wait()
            .then(|| Guard(self, core::marker::PhantomData))
    }
    pub fn lock(&self) -> Guard<'_, T> {
        self.gate.wait();
        Guard(self, core::marker::PhantomData)
    }
}
impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // A live guard exclusively holds the mutex permit.
        unsafe { &*self.0.data.get() }
    }
}
impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // Exclusive guard borrow prevents overlapping data references.
        unsafe { &mut *self.0.data.get() }
    }
}
impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        self.0.gate.signal()
    }
}

pub fn verify() {
    static COUNT: Mutex<u64> = Mutex::new(0);
    static EVENT: Semaphore = Semaphore::new(0);
    fn worker() {
        for _ in 0..32 {
            let mut count = COUNT.lock();
            let before = *count;
            crate::arch::reschedule();
            *count = before + 1;
        }
        EVENT.signal()
    }
    let a = scheduler::spawn(worker).unwrap();
    let b = scheduler::spawn(worker).unwrap();
    EVENT.wait();
    EVENT.wait();
    scheduler::join(a);
    scheduler::join(b);
    assert_eq!(*COUNT.lock(), 64);
    log!("INFO", "mutex: 64 contended increments; semaphore wake OK");
}
