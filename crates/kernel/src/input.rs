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
        // Coalesce a mouse move into the queued tail move with
        // the same buttons. While the compositor is busy the
        // PS/2 IRQ can produce far more packets than the queue
        // holds; merging keeps the total motion and the button
        // state instead of dropping events, and the desktop
        // wakes to one move instead of a backlog.
        if let Event::Mouse { dx, dy, buttons } = event
            && q.len > 0
            && let Some(Event::Mouse {
                dx: tail_dx,
                dy: tail_dy,
                buttons: tail_buttons,
            }) = &mut q.items[(q.read + q.len - 1) % LEN]
            && *tail_buttons == buttons
        {
            *tail_dx = tail_dx.saturating_add(dx);
            *tail_dy = tail_dy.saturating_add(dy);
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_moves_coalesce_instead_of_dropping() {
        for _ in 0..(LEN + 50) {
            push(Event::Mouse {
                dx: 1,
                dy: -1,
                buttons: 0,
            });
        }
        assert_eq!(
            take(true),
            Some(Event::Mouse {
                dx: (LEN + 50) as i16,
                dy: -((LEN + 50) as i16),
                buttons: 0,
            })
        );
        assert_eq!(take(true), None);
        // A button change is a new event, never merged away.
        push(Event::Mouse {
            dx: 0,
            dy: 0,
            buttons: 1,
        });
        push(Event::Mouse {
            dx: 5,
            dy: 0,
            buttons: 0,
        });
        assert_eq!(
            take(true),
            Some(Event::Mouse {
                dx: 0,
                dy: 0,
                buttons: 1,
            })
        );
        assert_eq!(
            take(true),
            Some(Event::Mouse {
                dx: 5,
                dy: 0,
                buttons: 0,
            })
        );
    }
}
