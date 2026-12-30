// Shared by the VM and generated Rust. A weak reference prevents address
// reuse while a cursor is cached. Never compare the contents on a hit.
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

struct Cursor {
    text: Weak<str>,
    scalar: usize,
    byte: usize,
    length: Option<usize>,
}

impl Cursor {
    fn matches(&self, text: &Rc<str>) -> bool {
        std::ptr::eq(self.text.as_ptr(), Rc::as_ptr(text))
    }
}

fn with_cursor<T>(text: &Rc<str>, f: impl FnOnce(&mut Cursor) -> T) -> T {
    // Keep two positions for loops comparing two strings. The cache never
    // grows with the number or length of the strings being traversed.
    thread_local! {
        static RECENT: RefCell<[Option<Cursor>; 2]> = const { RefCell::new([None, None]) };
    }
    RECENT.with_borrow_mut(|recent| {
        if !recent[0].as_ref().is_some_and(|c| c.matches(text)) {
            recent.swap(0, 1);
        }
        if !recent[0].as_ref().is_some_and(|c| c.matches(text)) {
            recent[0] = Some(Cursor {
                text: Rc::downgrade(text),
                scalar: 0,
                byte: 0,
                length: None,
            });
        }
        f(recent[0].as_mut().unwrap())
    })
}

pub(super) fn length(text: &Rc<str>) -> usize {
    with_cursor(text, |c| {
        *c.length.get_or_insert_with(|| text.chars().count())
    })
}

pub(super) fn at(text: &Rc<str>, index: usize) -> Option<char> {
    if index >= text.len() {
        return None;
    }
    with_cursor(text, |c| {
        if c.length == Some(text.len()) {
            return Some(char::from(text.as_bytes()[index]));
        }
        // Walk from the last scalar, or restart for a jump near the start.
        let (byte, ch) = if index >= c.scalar {
            let (delta, ch) = text[c.byte..].char_indices().nth(index - c.scalar)?;
            (c.byte + delta, ch)
        } else if c.scalar - index <= index {
            text[..c.byte]
                .char_indices()
                .nth_back(c.scalar - index - 1)?
        } else {
            text.char_indices().nth(index)?
        };
        c.scalar = index;
        c.byte = byte;
        Some(ch)
    })
}
