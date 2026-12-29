//! Lidarr's `Distance`: weighted penalties, normalised by their maximum.

use crate::music::decision::mapping::{compared, levenshtein_coefficient};

/// `Distance.Weights`.
pub fn weight(key: &str) -> f64 {
    match key {
        "source" => 2.0,
        "artist" => 3.0,
        "album" => 3.0,
        "media_count" => 1.0,
        "media_format" => 1.0,
        "year" => 1.0,
        "country" => 0.5,
        "label" => 0.5,
        "catalog_number" => 0.5,
        "album_disambiguation" => 0.5,
        "album_id" => 5.0,
        "tracks" => 2.0,
        "missing_tracks" => 0.6,
        "unmatched_tracks" => 0.9,
        "track_title" => 3.0,
        "track_artist" => 2.0,
        "track_index" => 1.0,
        "track_length" => 2.0,
        "recording_id" => 10.0,
        _ => 0.0,
    }
}

/// The penalties by key, in the order they were first added.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Distance {
    pub penalties: Vec<(&'static str, Vec<f64>)>,
}

/// `string.RemoveAccent`: the non-spacing marks of the canonical
/// decomposition taken out.
pub fn remove_accent(s: &str) -> String {
    crate::parser::title::remove_accent(s)
}

/// `char.IsLetterOrDigit`: the letters (L*) and the decimal digits (Nd)
/// only; Rust's `is_alphanumeric` also keeps the letter numbers (`Ⅳ`), the
/// other numbers (`½`, `²`) and the marks that are alphabetic.
fn is_letter_or_digit(c: char) -> bool {
    let letter = c.is_alphabetic() && !c.is_numeric() && !unicode_normalization::char::is_combining_mark(c);
    letter || is_decimal_digit(c)
}

/// The first code point of each run of ten decimal digits (Nd), from the
/// Unicode 15.1.0 data.
const DECIMAL_ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6, 0xE50,
    0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40,
    0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10, 0x104A0, 0x10D30, 0x11066,
    0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650, 0x116C0, 0x11730, 0x118E0, 0x11950,
    0x11C50, 0x11D50, 0x11DA0, 0x11F50, 0x16A60, 0x16AC0, 0x16B50, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC,
    0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0, 0x1E950, 0x1FBF0,
];

/// General category Nd.
fn is_decimal_digit(c: char) -> bool {
    let c = c as u32;
    DECIMAL_ZEROS.iter().any(|z| (*z..*z + 10).contains(&c))
}

/// `Distance.Clean`: lower case, accents off, letters and digits only.
fn clean(s: &str) -> String {
    remove_accent(&s.to_lowercase())
        .chars()
        .filter(|c| is_letter_or_digit(*c))
        .collect()
}

impl Distance {
    pub fn new() -> Distance {
        Distance::default()
    }

    /// `Reasons`: the keys with a penalty, `_` read as a space.
    pub fn reasons(&self) -> String {
        let keys: Vec<String> = self
            .penalties
            .iter()
            .filter(|(_, v)| v.iter().cloned().fold(f64::MIN, f64::max) > 0.0)
            .map(|(k, _)| k.replace('_', " "))
            .collect();
        if keys.is_empty() {
            String::new()
        } else {
            format!("[{}]", keys.join(", "))
        }
    }

    fn max_of<'a>(it: impl Iterator<Item = &'a (&'static str, Vec<f64>)>) -> f64 {
        it.map(|(k, v)| v.len() as f64 * weight(k)).sum()
    }

    fn raw_of<'a>(it: impl Iterator<Item = &'a (&'static str, Vec<f64>)>) -> f64 {
        it.map(|(k, v)| v.iter().sum::<f64>() * weight(k)).sum()
    }

    pub fn max_distance(&self) -> f64 {
        Self::max_of(self.penalties.iter())
    }

    pub fn raw_distance(&self) -> f64 {
        Self::raw_of(self.penalties.iter())
    }

    pub fn normalized_distance(&self) -> f64 {
        let max = self.max_distance();
        if max > 0.0 {
            self.raw_distance() / max
        } else {
            0.0
        }
    }

    /// `NormalizedDistanceExcluding(keys)`.
    pub fn normalized_distance_excluding(&self, keys: &[&str]) -> f64 {
        let kept = || self.penalties.iter().filter(|(k, _)| !keys.contains(k));
        let max = Self::max_of(kept());
        if max > 0.0 {
            Self::raw_of(kept()) / max
        } else {
            0.0
        }
    }

    pub fn add(&mut self, key: &'static str, dist: f64) {
        match self.penalties.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(dist),
            None => self.penalties.push((key, vec![dist])),
        }
    }

    pub fn add_ratio(&mut self, key: &'static str, value: f64, target: f64) {
        let dist = if target > 0.0 {
            value.min(target).max(0.0) / target
        } else {
            0.0
        };
        self.add(key, dist);
    }

    pub fn add_number(&mut self, key: &'static str, value: i64, target: i64) {
        // One penalty for each: more discs apart than any box set has are
        // no farther. Not in the original.
        let diff = (value - target).abs().min(1000);
        if diff > 0 {
            for _ in 0..diff {
                self.add(key, 1.0);
            }
        } else {
            self.add(key, 0.0);
        }
    }

    pub fn add_string(&mut self, key: &'static str, value: Option<&str>, target: Option<&str>) {
        let v = clean(compared(value.unwrap_or("")));
        let t = clean(compared(target.unwrap_or("")));
        if v.trim().is_empty() && !t.trim().is_empty() {
            self.add(key, 1.0);
        } else if v.trim().is_empty() && t.trim().is_empty() {
            self.add(key, 0.0);
        } else {
            self.add(key, 1.0 - levenshtein_coefficient(&v, &t));
        }
    }

    pub fn add_bool(&mut self, key: &'static str, expr: bool) {
        self.add(key, if expr { 1.0 } else { 0.0 });
    }

    pub fn add_equality<T: PartialEq>(&mut self, key: &'static str, value: &T, options: &[T]) {
        self.add(key, if options.contains(value) { 0.0 } else { 1.0 });
    }

    /// `AddPriority(key, value, options)`.
    pub fn add_priority<T: PartialEq>(&mut self, key: &'static str, value: &T, options: &[T]) {
        let unit = 1.0
            / if options.is_empty() {
                1.0
            } else {
                options.len() as f64
            };
        match options.iter().position(|o| o == value) {
            None => self.add(key, 1.0),
            Some(i) => self.add(key, i as f64 * unit),
        }
    }

    /// `AddPriority(key, values, options)`.
    pub fn add_priority_any<T: PartialEq>(&mut self, key: &'static str, values: &[T], options: &[T]) {
        for (i, o) in options.iter().enumerate() {
            if values.contains(o) {
                self.add(key, i as f64 / options.len() as f64);
                return;
            }
        }
        self.add(key, 1.0);
    }
}

#[cfg(test)]
mod clean_tests {
    #[test]
    fn a_number_far_off_adds_a_bounded_count_of_penalties() {
        let count = |value: i64| {
            let mut d = super::Distance::new();
            d.add_number("media_count", value, 1);
            d.penalties[0].1.len()
        };
        assert_eq!(count(1), 1);
        assert_eq!(count(334), 333);
        assert_eq!(count(i64::from(i32::MAX)), 1000);
    }

    #[test]
    fn only_letters_and_decimal_digits_are_kept() {
        assert_eq!(super::clean("Ⅳ ½ ² Café-9 ٣"), "cafe9٣");
    }
}
