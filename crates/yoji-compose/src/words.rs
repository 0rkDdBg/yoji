//! Language of the text yoji adds to outgoing mail, such as the line above a
//! quoted reply and the headers of a forwarded message. It follows the
//! interface language, which the app sets. Until then it is Chinese.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}
