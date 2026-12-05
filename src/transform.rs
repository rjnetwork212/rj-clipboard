//! "Paste special" text transforms.

pub const NAMES: [&str; 11] = [
    "HURUF BESAR",
    "huruf kecil",
    "Kapital Tiap Kata",
    "Kapital awal kalimat",
    "bALIK kAPITAL",
    "Pangkas spasi tepi",
    "Hapus baris baru",
    "camelCase",
    "snake_case",
    "kebab-case",
    "Tambah tanggal/jam (UTC)",
];

fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for c in text.chars() {
        let boundary = !c.is_alphanumeric() || (c.is_uppercase() && previous_lower);
        if boundary && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        if c.is_alphanumeric() {
            current.extend(c.to_lowercase());
        }
        previous_lower = c.is_lowercase() || c.is_numeric();
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `YYYY-MM-DD HH:MM:SS` for a Unix timestamp, UTC.
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // civil-from-days (Howard Hinnant)
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

pub fn apply(name: &str, text: &str) -> Option<String> {
    let index = NAMES.iter().position(|n| *n == name)?;
    Some(match index {
        0 => text.to_uppercase(),
        1 => text.to_lowercase(),
        2 => {
            let mut start = true;
            let mut out = String::new();
            for c in text.chars() {
                if start {
                    out.extend(c.to_uppercase());
                } else {
                    out.push(c);
                }
                start = c.is_whitespace();
            }
            out
        }
        3 => {
            let (mut start, mut ended) = (true, false);
            let mut out = String::new();
            for c in text.to_lowercase().chars() {
                if start && c.is_alphanumeric() {
                    out.extend(c.to_uppercase());
                    start = false;
                } else {
                    out.push(c);
                }
                if ended && c.is_whitespace() {
                    start = true;
                }
                ended = matches!(c, '.' | '!' | '?');
            }
            out
        }
        4 => text
            .chars()
            .map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().to_string()
                } else {
                    c.to_uppercase().to_string()
                }
            })
            .collect(),
        5 => text.trim().to_string(),
        6 => text.split_whitespace().collect::<Vec<_>>().join(" "),
        7 => words(text)
            .iter()
            .enumerate()
            .map(|(i, w)| if i == 0 { w.clone() } else { capitalize(w) })
            .collect(),
        8 => words(text).join("_"),
        9 => words(text).join("-"),
        _ => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            format!("{text}\n{}", utc(now))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transform() {
        let t = |i: usize, s: &str| apply(NAMES[i], s).unwrap();
        assert_eq!(t(0, "aBc é"), "ABC É");
        assert_eq!(t(1, "aBc É"), "abc é");
        assert_eq!(t(2, "halo  dunia\nbaru"), "Halo  Dunia\nBaru");
        assert_eq!(t(3, "HALO. apa KABAR? baik"), "Halo. Apa kabar? Baik");
        assert_eq!(t(4, "aBc"), "AbC");
        assert_eq!(t(5, "  a b \n"), "a b");
        assert_eq!(t(6, "a\n\n b "), "a b");
        assert_eq!(t(7, "hello big_world"), "helloBigWorld");
        assert_eq!(t(8, "helloBig World"), "hello_big_world");
        assert_eq!(t(9, "Hello_big world"), "hello-big-world");
        assert!(t(10, "x").starts_with("x\n20"));
        assert_eq!(apply("tidak ada", "x"), None);
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_709_251_199), "2024-02-29 23:59:59");
    }
}
