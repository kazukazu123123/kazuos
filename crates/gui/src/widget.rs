use super::{Canvas, GLYPH_H, Rect};

// Shared button widget: one look and one click rule for every
// app, instead of each app shading its own rectangles. The
// palette is the dark slate and blue the client apps already
// used, with square corners.
//
// A click fires only on release inside the button where the
// press began. Dragging off un-presses it and releasing
// outside cancels, so a press that started elsewhere never
// fires it either. Hover comes from the same pointer events:
// the compositor reports the cursor leaving a window once
// with outside coordinates, which clears it.
pub struct Button {
    held: bool,
    armed: bool,
    pub pressed: bool,
    pub hovered: bool,
    // Toggle state for tabs and on/off switches. The app owns
    // the meaning and sets this before drawing.
    pub selected: bool,
    // A disabled button never arms, hovers, or fires, and it
    // draws dimmed. The app sets this as its state changes.
    pub enabled: bool,
}
impl Default for Button {
    fn default() -> Self {
        Self {
            held: false,
            armed: false,
            pressed: false,
            hovered: false,
            selected: false,
            enabled: true,
        }
    }
}
impl Button {
    pub fn update(&mut self, r: Rect, x: i32, y: i32, buttons: u8) -> bool {
        let down = buttons & 1 != 0;
        let inside = r.contains(x, y);
        self.hovered = self.enabled && inside;
        if down && !self.held {
            self.armed = self.enabled && inside;
        }
        let fire = self.enabled && self.held && !down && self.armed && inside;
        self.held = down;
        self.pressed = self.enabled && self.armed && down && inside;
        fire
    }
    pub fn draw(&self, c: &mut Canvas, r: Rect, label: &str) {
        let state = if !self.enabled {
            State::Disabled
        } else if self.pressed {
            State::Pressed
        } else if self.selected && self.hovered {
            State::SelectedHover
        } else if self.selected {
            State::Selected
        } else if self.hovered {
            State::Hover
        } else {
            State::Normal
        };
        draw_button(c, r, label, state);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum State {
    Normal,
    Hover,
    Pressed,
    Selected,
    SelectedHover,
    Disabled,
}
// The one button palette. Canvas::button, the legacy entry
// point for apps not yet on the widget, draws through here
// too so old and new buttons match.
pub(crate) fn draw_button(c: &mut Canvas, r: Rect, label: &str, state: State) {
    let (border, face, text) = match state {
        State::Normal => (0x5fa5dc, 0x2d3746, 0xebf0f5),
        State::Hover => (0x7db8e8, 0x36455c, 0xebf0f5),
        State::Pressed => (0x7db8e8, 0x376491, 0xebf0f5),
        State::Selected => (0x7d93ad, 0x2d4b69, 0xe6ebf0),
        State::SelectedHover => (0x9db4cc, 0x35587e, 0xe6ebf0),
        State::Disabled => (0x465466, 0x202938, 0x96a5b4),
    };
    c.framed(r, border, face);
    // The label stays put in every state; only the face
    // color shows the press.
    c.text_ellipsized(r.0 + 8, r.1 + (r.3 - GLYPH_H) / 2, text, label, r.2 - 16);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OPAQUE;
    #[test]
    fn hover_click_and_disabled() {
        let r = Rect(10, 10, 64, 24);
        let mut b = Button::default();
        // Hover tracks the cursor and clears outside.
        assert!(!b.update(r, 20, 20, 0));
        assert!(b.hovered && !b.pressed);
        assert!(!b.update(r, 200, 20, 0));
        assert!(!b.hovered);
        // Press inside, drag off, release outside: no click.
        assert!(!b.update(r, 20, 20, 1));
        assert!(b.pressed);
        assert!(!b.update(r, 200, 20, 1));
        assert!(!b.pressed);
        assert!(!b.update(r, 200, 20, 0));
        // Press outside, release inside: no click.
        assert!(!b.update(r, 200, 20, 1));
        assert!(!b.update(r, 20, 20, 0));
        // Press and release inside: one click.
        assert!(!b.update(r, 20, 20, 1));
        assert!(b.update(r, 20, 20, 0));
        // Disabled: no hover, no press, no click.
        b.enabled = false;
        assert!(!b.update(r, 20, 20, 0));
        assert!(!b.hovered);
        assert!(!b.update(r, 20, 20, 1));
        assert!(!b.pressed);
        assert!(!b.update(r, 20, 20, 0));
    }
    #[test]
    fn draw_states_use_the_palette() {
        let r = Rect(0, 0, 64, 24);
        let face = |b: &Button| {
            let mut pixels = [0; 64 * 24];
            b.draw(&mut Canvas::new(&mut pixels, 64, 24), r, "OK");
            pixels[12 * 64 + 40]
        };
        assert_eq!(face(&Button::default()), 0x2d3746 | OPAQUE);
        // Square corners: the corner pixel is border, not clear.
        let mut pixels = [0; 64 * 24];
        Button::default().draw(&mut Canvas::new(&mut pixels, 64, 24), r, "OK");
        assert_eq!(pixels[0], 0x5fa5dc | OPAQUE);
        assert_eq!(pixels[63], 0x5fa5dc | OPAQUE);
        let mut b = Button {
            hovered: true,
            ..Button::default()
        };
        assert_eq!(face(&b), 0x36455c | OPAQUE);
        b.selected = true;
        assert_eq!(face(&b), 0x35587e | OPAQUE);
        b.hovered = false;
        assert_eq!(face(&b), 0x2d4b69 | OPAQUE);
        b.enabled = false;
        assert_eq!(face(&b), 0x202938 | OPAQUE);
        // The label does not move when pressed: the first
        // text-colored pixel sits at the same place.
        let first_text = |b: &Button| {
            let mut pixels = [0; 64 * 24];
            b.draw(&mut Canvas::new(&mut pixels, 64, 24), r, "OK");
            pixels.iter().position(|&p| p == 0xebf0f5 | OPAQUE)
        };
        let pressed = Button {
            pressed: true,
            ..Button::default()
        };
        assert_eq!(first_text(&pressed), first_text(&Button::default()));
    }
}
