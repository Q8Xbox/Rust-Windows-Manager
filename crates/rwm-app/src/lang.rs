//! Interface language: English (the default, left to right) or Arabic (right to left).
//! Chosen from the rail and remembered in a one-word file beside the journal.
//!
//! Every user-facing string is written in both languages where it is used:
//! `l!("عربي", "English")` for fixed text and `lf!("… {} …", "… {} …", args)` for formatted text.

use std::sync::atomic::{AtomicBool, Ordering};

static EN: AtomicBool = AtomicBool::new(false);
/// Set by the off-screen renderer: switching language there must not change the saved choice.
static TRANSIENT: AtomicBool = AtomicBool::new(false);

/// True when the interface is in English.
pub fn en() -> bool {
    EN.load(Ordering::Relaxed)
}

fn path() -> std::path::PathBuf {
    crate::journal_dir().with_file_name("language")
}

/// Read the saved choice; English when there is none.
pub fn load() {
    let en = std::fs::read_to_string(path())
        .map(|s| s.trim() != "ar")
        .unwrap_or(true);
    EN.store(en, Ordering::Relaxed);
}

/// Switch language and remember the choice.
pub fn set(en: bool) {
    EN.store(en, Ordering::Relaxed);
    if TRANSIENT.load(Ordering::Relaxed) {
        return;
    }
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, if en { "en" } else { "ar" });
}

/// Use a language for this process only (the off-screen renderer), without saving it.
#[cfg(feature = "shots")]
pub fn use_for_now(en: bool) {
    EN.store(en, Ordering::Relaxed);
    TRANSIENT.store(true, Ordering::Relaxed);
}

/// Pick the catalog text in the interface language.
pub fn pick(t: &rwm_tweaks::catalog::Text) -> &str {
    if en() { &t.en } else { &t.ar }
}

/// "n <noun>" in the interface language. Arabic has four forms (1, 2, 3–10, 11+; the first two
/// carry no digit, e.g. "تغيير واحد", "تغييران"); English has two ("1 change", "5 changes").
pub fn count(n: usize, ar: [&str; 4], en: [&str; 2]) -> String {
    count_in(self::en(), n, ar, en)
}

fn count_in(english: bool, n: usize, ar: [&str; 4], en: [&str; 2]) -> String {
    if english {
        format!("{n} {}", if n == 1 { en[0] } else { en[1] })
    } else {
        crate::ui::count_ar(n, ar[0], ar[1], ar[2], ar[3])
    }
}

/// Right-to-left mark for Arabic lines that start with a Latin word; nothing in English.
pub fn rlm() -> &'static str {
    if en() { "" } else { "\u{200F}" }
}

/// List separator: the Arabic comma, or ", ".
pub fn comma() -> &'static str {
    if en() { ", " } else { "، " }
}

/// Fixed text in both languages: `l!("عربي", "English")`.
#[macro_export]
macro_rules! l {
    ($ar:expr, $en:expr $(,)?) => {
        if $crate::lang::en() { $en } else { $ar }
    };
}

/// Formatted text in both languages, with the same arguments:
/// `lf!("حُذف {}", "Deleted {}", name)`. Inline captures (`{name}`) work too.
#[macro_export]
macro_rules! lf {
    ($ar:literal, $en:literal $(, $($arg:tt)+)?) => {
        if $crate::lang::en() { format!($en $(, $($arg)+)?) } else { format!($ar $(, $($arg)+)?) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tests run in parallel and other tests expect Arabic, so the shared switch is never flipped here.
    #[test]
    fn arabic_by_default_and_counts_in_both() {
        let n = 3;
        assert_eq!(l!("نعم", "Yes"), "نعم");
        assert_eq!(lf!("{n} عناصر", "{n} items"), "3 عناصر");
        assert_eq!(lf!("{} عناصر", "{} items", n), "3 عناصر");
        let forms = ["تغيير واحد", "تغييران", "تغييرات", "تغييرًا"];
        assert_eq!(
            count_in(false, 1, forms, ["change", "changes"]),
            "تغيير واحد"
        );
        assert_eq!(
            count_in(false, 11, forms, ["change", "changes"]),
            "11 تغييرًا"
        );
        assert_eq!(count_in(true, 1, forms, ["change", "changes"]), "1 change");
        assert_eq!(count_in(true, 5, forms, ["change", "changes"]), "5 changes");
    }
}
