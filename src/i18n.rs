//! Interface language: English (default) or Ukrainian.
//!
//! Both texts live side by side at the call site, so nothing can get lost or drift apart:
//! `l!("New session", "Нова сесія")` for plain text, `lf!("{n} files", "{n} файлів")` for formatted text.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Uk,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Uk => "uk",
        }
    }
    pub fn from_code(c: &str) -> Lang {
        if c.eq_ignore_ascii_case("uk") || c.eq_ignore_ascii_case("ua") {
            Lang::Uk
        } else {
            Lang::En
        }
    }
    /// Name of the language in itself, for the switcher.
    pub fn native(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Uk => "Українська",
        }
    }
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Uk];
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set(l: Lang) {
    LANG.store(if l == Lang::Uk { 1 } else { 0 }, Ordering::Relaxed);
}

pub fn get() -> Lang {
    if is_uk() {
        Lang::Uk
    } else {
        Lang::En
    }
}

#[inline]
pub fn is_uk() -> bool {
    LANG.load(Ordering::Relaxed) == 1
}

/// Plain text in the current language: `l!("English", "Українська")` → `&'static str`.
#[macro_export]
macro_rules! l {
    ($en:literal, $uk:literal $(,)?) => {
        if $crate::i18n::is_uk() {
            $uk
        } else {
            $en
        }
    };
}

/// Formatted text in the current language: `lf!("{n} files", "{n} файлів")` → `String`.
/// Inline captures (`{n}`) and extra arguments both work: `lf!("{} of {}", "{} з {}", a, b)`.
#[macro_export]
macro_rules! lf {
    ($en:literal, $uk:literal $(, $($arg:tt)*)?) => {
        if $crate::i18n::is_uk() {
            format!($uk $(, $($arg)*)?)
        } else {
            format!($en $(, $($arg)*)?)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_language() {
        // global state: other tests run in parallel, so only the default (English) path is checked
        let n = 3;
        assert_eq!(crate::l!("New session", "Нова сесія"), "New session");
        assert_eq!(crate::lf!("{n} files", "{n} файлів"), "3 files");
        assert_eq!(Lang::from_code("uk"), Lang::Uk);
        assert_eq!(Lang::from_code("xx"), Lang::En);
    }
}
