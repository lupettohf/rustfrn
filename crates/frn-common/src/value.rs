//! Textual value types used in the configuration files and on command lines.

pub fn parse_bool(s: &str) -> Option<bool> {
    let s = s.trim();
    if let Ok(n) = s.parse::<i64>() {
        return Some(n != 0);
    }
    match s.to_ascii_uppercase().as_str() {
        "TRUE" | "YES" | "ON" | "T" | "Y" => Some(true),
        "FALSE" | "NO" | "OFF" | "F" | "N" => Some(false),
        _ => None,
    }
}

/// Time spans such as `1y`, `1h30m`, `90` (seconds). Months use the unit `o`.
pub fn parse_time(s: &str) -> Option<i64> {
    let (mut total, mut num, mut digits, mut seen) = (0i64, 0i64, 0, String::new());
    for c in s.chars().filter(|c| !c.is_whitespace()) {
        if let Some(d) = c.to_digit(10) {
            digits += 1;
            if digits > 9 {
                return None;
            }
            num = num * 10 + i64::from(d);
            continue;
        }
        let c = c.to_ascii_lowercase();
        let unit = match c {
            'y' => 31_556_736,
            'o' => 2_629_728,
            'd' => 86_400,
            'h' => 3_600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        if digits == 0 || seen.contains(c) {
            return None;
        }
        seen.push(c);
        total += num * unit;
        (num, digits) = (0, 0);
    }
    if digits > 0 {
        if seen.contains('s') {
            return None;
        }
        total += num;
    }
    (digits > 0 || !seen.is_empty()).then_some(total)
}

pub fn format_time(secs: i64) -> String {
    let s = secs.max(0);
    let parts = [(s / 86400, 'd'), (s / 3600 % 24, 'h'), (s / 60 % 60, 'm'), (s % 60, 's')];
    let first = parts.iter().position(|p| p.0 != 0).unwrap_or(3);
    parts[first..]
        .iter()
        .enumerate()
        .map(|(i, (n, u))| if i == 0 { format!("{n}{u}") } else { format!("{n:02}{u}") })
        .collect()
}

pub fn parse_port(s: &str) -> Option<u16> {
    s.trim().parse().ok().filter(|p| *p != 0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpVersion {
    Both,
    V4,
    V6,
}

impl IpVersion {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "46" | "64" => Some(Self::Both),
            "4" => Some(Self::V4),
            "6" => Some(Self::V6),
            _ => None,
        }
    }
    pub fn v4(self) -> bool {
        self != Self::V6
    }
    pub fn v6(self) -> bool {
        self != Self::V4
    }
}

/// Single character with escapes: `\t`, `\X<hex>`, `\UX<hex>`, `\<decimal>`, `\\`.
pub fn parse_char(s: &str) -> Option<char> {
    let Some(esc) = s.strip_prefix('\\') else { return s.chars().next() };
    let up = esc.to_ascii_uppercase();
    if up == "T" {
        Some('\t')
    } else if esc.starts_with('\\') || esc.is_empty() {
        Some('\\')
    } else if let Some(h) = up.strip_prefix("UX").or_else(|| up.strip_prefix('X')) {
        char::from_u32(u32::from_str_radix(h, 16).ok()?)
    } else {
        char::from_u32(up.parse().ok()?)
    }
}

pub fn yes_no(b: bool) -> &'static str {
    if b {
        "Yes"
    } else {
        "No"
    }
}

/// A host name as DNS wants it: labels with letters outside ASCII in their
/// `xn--` form. None if there cannot be such a name.
pub fn ascii_host(host: &str) -> Option<String> {
    if host.is_ascii() {
        return Some(host.to_owned());
    }
    let label = |l: &str| {
        let l = if l.is_ascii() { l.to_owned() } else { format!("xn--{}", punycode(&l.to_lowercase())?) };
        (1..=63).contains(&l.len()).then_some(l)
    };
    let labels: Option<Vec<_>> = host.split('.').map(label).collect();
    labels.map(|l| l.join(".")).filter(|h| h.len() <= 253)
}

/// RFC 3492, for a single label.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    let chars: Vec<u32> = label.chars().map(u32::from).collect();
    // More than fits in a label anyway, and nothing can overflow below.
    if chars.len() > 63 {
        return None;
    }
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    let mut done = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (128, 0, 72);
    while (done as usize) < chars.len() {
        let next = *chars.iter().filter(|c| **c >= n).min()?;
        delta += (next - n) * (done + 1);
        n = next;
        for &c in &chars {
            if c < n {
                delta += 1;
            }
            if c != n {
                continue;
            }
            let mut q = delta;
            for k in (BASE..).step_by(BASE as usize) {
                let t = k.saturating_sub(bias).clamp(1, 26);
                let digit = if q < t { q } else { t + (q - t) % (BASE - t) };
                out.push(char::from(if digit < 26 { b'a' + digit as u8 } else { b'0' + digit as u8 - 26 }));
                if q < t {
                    break;
                }
                q = (q - t) / (BASE - t);
            }
            let mut d = if done == basic { delta / 700 } else { delta / 2 };
            d += d / (done + 1);
            let mut k = 0;
            while d > 455 {
                d /= BASE - 1;
                k += BASE;
            }
            bias = k + BASE * d / (d + 38);
            delta = 0;
            done += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

pub fn is_valid_email(s: &str) -> bool {
    let Some((user, host)) = s.split_once('@') else { return false };
    !user.is_empty()
        && host.contains('.')
        && !host.contains('@')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && s.len() <= 254
        && !s.chars().any(|c| c.is_whitespace() || c.is_control() || "<>|,;\"\\".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_names() {
        // As the original server announces them.
        for (a, b) in [
            ("bücher.example", "xn--bcher-kva.example"),
            ("BÜCHER.example", "xn--bcher-kva.example"),
            ("радио.рф", "xn--80aimyg.xn--p1ai"),
            ("straße.de", "xn--strae-oqa.de"),
            ("日本.jp", "xn--wgv71a.jp"),
            ("ünï-ab.x.ö", "xn--n-ab-5pa0f.x.xn--nda"),
            ("ESEMPIO.It", "ESEMPIO.It"),
            ("::1", "::1"),
        ] {
            assert_eq!(ascii_host(a).as_deref(), Some(b));
        }
        for bad in ["a..ü.de", &"ü".repeat(70), &"\u{10ffff}".repeat(63), &"ü.".repeat(200)] {
            assert_eq!(ascii_host(bad), None);
        }
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("1y"), Some(31_556_736));
        assert_eq!(parse_time("1h 30M"), Some(5400));
        assert_eq!(parse_time("2m5"), Some(125));
        for bad in ["", "h", "1x", "1h1h", "1234567890", "-3"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
        assert_eq!(format_time(3), "3s");
        assert_eq!(format_time(86405), "1d00h00m05s");
        assert_eq!(format_time(0), "0s");
    }
    #[test]
    fn chars_and_bools() {
        assert_eq!(parse_char("\\t"), Some('\t'));
        assert_eq!(parse_char("\\X7c"), Some('|'));
        assert_eq!(parse_char("\\59"), Some(';'));
        assert_eq!(parse_char(";x"), Some(';'));
        assert_eq!((parse_bool("on"), parse_bool("2"), parse_bool("maybe")), (Some(true), Some(true), None));
    }
}
