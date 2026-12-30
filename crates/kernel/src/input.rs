use crate::bsp::Cell;
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Key { code: u16, down: bool },
    Mouse { dx: i16, dy: i16, buttons: u8 },
}

const LEN: usize = 128;
struct Queue {
    items: [Option<Event>; LEN],
    read: usize,
    len: usize,
    dropped: u64,
}
static QUEUE: Cell<Queue> = Cell::new(Queue {
    items: [None; LEN],
    read: 0,
    len: 0,
    dropped: 0,
});

pub fn push(event: Event) {
    QUEUE.with(|q| {
        if q.len == LEN {
            q.dropped = q.dropped.saturating_add(1);
            return;
        }
        q.items[(q.read + q.len) % LEN] = Some(event);
        q.len += 1;
    });
    crate::scheduler::input_ready();
}

pub fn front() -> Option<Event> {
    QUEUE.with(|q| q.items[q.read])
}

pub fn take(mouse: bool) -> Option<Event> {
    let (event, dropped) = QUEUE.with(|q| {
        let Some(index) = (0..q.len)
            .find(|i| matches!(q.items[(q.read + i) % LEN], Some(Event::Mouse { .. })) == mouse)
        else {
            return (None, 0);
        };
        let item = q.items[(q.read + index) % LEN].take();
        for i in (1..=index).rev() {
            q.items[(q.read + i) % LEN] = q.items[(q.read + i - 1) % LEN]
        }
        q.items[q.read] = None;
        q.read = (q.read + 1) % LEN;
        q.len -= 1;
        (item, core::mem::take(&mut q.dropped))
    });
    if dropped != 0 {
        log!("WARN", "input queue dropped {dropped} events")
    }
    event
}
