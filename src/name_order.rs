//! Orders file names the way the system's file manager does, so a folder
//! lists in the same order as in Explorer or Finder: numbers by value, case
//! ignored, and letters, symbols and Chinese (by pinyin, on a Chinese system)
//! by the system language's rules. Linux has no one file manager to follow,
//! so there it's numbers by value and the rest by code point.

use std::cmp::Ordering;

/// Compares two names as the system's file manager would.
pub fn cmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    system::cmp(a, b)
}

#[cfg(windows)]
mod system {
    use std::cmp::Ordering;

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        /// What Explorer sorts file names with.
        fn StrCmpLogicalW(psz1: *const u16, psz2: *const u16) -> i32;
    }

    pub fn cmp(a: &str, b: &str) -> Ordering {
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (a, b) = (wide(a), wide(b));
        unsafe { StrCmpLogicalW(a.as_ptr(), b.as_ptr()) }.cmp(&0)
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::cmp::Ordering;

    use objc2_foundation::{NSComparisonResult, NSString};

    /// What Finder sorts file names with.
    pub fn cmp(a: &str, b: &str) -> Ordering {
        // Sorting runs on background threads too, which have no pool to
        // take what Foundation hands back autoreleased.
        objc2::rc::autoreleasepool(|_| {
            let (a, b) = (NSString::from_str(a), NSString::from_str(b));
            match a.localizedStandardCompare(&b) {
                NSComparisonResult::Ascending => Ordering::Less,
                NSComparisonResult::Descending => Ordering::Greater,
                _ => Ordering::Equal,
            }
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    pub use super::portable_cmp as cmp;
}

/// Numbers by value and case ignored; everything else by code point.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub fn portable_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| na.len().cmp(&nb.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&str], f: fn(&str, &str) -> Ordering) -> Vec<String> {
        let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| f(a, b));
        v
    }

    /// What every platform agrees on. Where Latin and Chinese go relative to
    /// each other depends on the system language, so they aren't mixed here.
    #[test]
    fn numbers_by_value_and_case_ignored() {
        for f in [cmp, portable_cmp] {
            assert_eq!(
                sorted(&["\u{7B2C}10\u{8BB2}.mp4", "\u{7B2C}2\u{8BB2}.mp4", "\u{7B2C}1\u{8BB2}.mp4"], f),
                ["\u{7B2C}1\u{8BB2}.mp4", "\u{7B2C}2\u{8BB2}.mp4", "\u{7B2C}10\u{8BB2}.mp4"],
            );
            assert_eq!(sorted(&["Intro.mp4", "ep02.mkv", "EP1.mkv"], f), ["EP1.mkv", "ep02.mkv", "Intro.mp4"]);
            assert_eq!(sorted(&["b10", "B9", "a100"], f), ["a100", "B9", "b10"]);
        }
    }

    /// Finder puts symbols before digits, as Explorer does; by code point "_"
    /// comes after them.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn symbols_come_first_like_the_file_manager() {
        assert_eq!(sorted(&["01.mp4", "_intro.mp4"], cmp), ["_intro.mp4", "01.mp4"]);
        assert_eq!(sorted(&["01.mp4", "_intro.mp4"], portable_cmp), ["01.mp4", "_intro.mp4"]);
    }

    #[test]
    fn equal_names_are_equal() {
        assert_eq!(cmp("a.mp4", "a.mp4"), Ordering::Equal);
        assert_eq!(cmp("", ""), Ordering::Equal);
    }
}

