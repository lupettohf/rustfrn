//! INI files that keep comments, ordering and unknown keys when edited.
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct Ini {
    lines: Vec<String>,
    crlf: bool,
}

fn section_name(line: &str) -> Option<&str> {
    let l = line.trim();
    l.strip_prefix('[')?.split_once(']').map(|(n, _)| n.trim())
}

fn is_comment(line: &str) -> bool {
    matches!(line.trim_start().chars().next(), None | Some('#' | ';'))
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    if is_comment(line) || section_name(line).is_some() {
        return None;
    }
    line.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Self { crlf: text.contains("\r\n"), lines: text.lines().map(str::to_owned).collect() }
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        // Like the original, fall back to one character per byte.
        Ok(Self::parse(&String::from_utf8(bytes).unwrap_or_else(|e| {
            e.as_bytes().iter().map(|&b| b as char).collect()
        })))
    }

    pub fn to_text(&self) -> String {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        self.lines.iter().flat_map(|l| [l.as_str(), nl]).collect()
    }

    /// Writes through a temporary file so a crash cannot truncate the config.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::fsutil::write_atomic(path, self.to_text().as_bytes())
    }

    fn entries<'a, 's>(
        &'a self,
        section: &'s str,
    ) -> impl Iterator<Item = (usize, &'a str, &'a str)> + use<'a, 's> {
        let mut inside = false;
        self.lines.iter().enumerate().filter_map(move |(i, l)| {
            if let Some(s) = section_name(l) {
                inside = same(s, section);
                return None;
            }
            key_value(l).filter(|_| inside).map(|(k, v)| (i, k, v))
        })
    }

    pub fn has_section(&self, section: &str) -> bool {
        self.lines.iter().filter_map(|l| section_name(l)).any(|s| same(s, section))
    }

    pub fn sections(&self) -> Vec<&str> {
        self.lines.iter().filter_map(|l| section_name(l)).collect()
    }

    pub fn keys<'a, 's>(
        &'a self,
        section: &'s str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a, 's> {
        self.entries(section).map(|(_, k, v)| (k, v))
    }

    /// Last assignment wins; an empty value counts as absent.
    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.entries(section).filter(|(_, k, _)| same(k, key)).last().map(|(_, _, v)| v).filter(|v| !v.is_empty())
    }

    /// Sets a value in place, or appends the key (and section) if missing.
    /// Line breaks are refused so that a value can never inject other keys.
    pub fn set(&mut self, section: &str, key: &str, value: &str) -> Result<(), &'static str> {
        let ctl = |s: &str| s.chars().any(char::is_control);
        if ctl(section) || section.is_empty() || section.contains(['[', ']']) {
            return Err("invalid section name");
        }
        if ctl(key) || key.is_empty() || key.contains(['=', '[']) || is_comment(key) {
            return Err("invalid parameter name");
        }
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err("invalid character in value");
        }
        let line = format!("{key}={value}");
        let hit =
            self.entries(section).filter(|(_, k, _)| same(k, key)).last().map(|(i, k, _)| (i, k.to_owned()));
        if let Some((i, name)) = hit {
            self.lines[i] = format!("{name}={value}");
            return Ok(());
        }
        match self.lines.iter().position(|l| section_name(l).is_some_and(|s| same(s, section))) {
            Some(start) => {
                let end = self.lines[start + 1..]
                    .iter()
                    .position(|l| section_name(l).is_some())
                    .map_or(self.lines.len(), |n| start + 1 + n);
                // Insert after the last assignment, before trailing blanks/comments.
                let at = (start + 1..end).rev().find(|&i| key_value(&self.lines[i]).is_some());
                self.lines.insert(at.unwrap_or(start) + 1, line);
            }
            None => {
                self.lines.extend([String::new(), format!("[{section}]"), line]);
            }
        }
        Ok(())
    }

    pub fn delete(&mut self, section: &str, key: &str) -> bool {
        let hits: Vec<_> =
            self.entries(section).filter(|(_, k, _)| same(k, key)).map(|(i, _, _)| i).collect();
        hits.iter().rev().for_each(|&i| drop(self.lines.remove(i)));
        !hits.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: &str = "# top\n[Server]\nA=1\n# note\nB = two ; words\n\n[System]\nLog=x\n";

    #[test]
    fn edits_keep_everything_else() {
        let mut i = Ini::parse(T);
        assert_eq!(i.get("server", "b"), Some("two ; words"));
        assert_eq!(i.get("System", "A"), None);
        i.set("SERVER", "a", "9").unwrap();
        i.set("Server", "New", "n").unwrap();
        i.set("Extra", "K", "v").unwrap();
        assert!(i.delete("System", "log"));
        assert_eq!(
            i.to_text(),
            "# top\n[Server]\nA=9\n# note\nB = two ; words\nNew=n\n\n[System]\n\n[Extra]\nK=v\n"
        );
    }
    #[test]
    fn last_duplicate_wins_across_sections() {
        let i = Ini::parse("\u{feff}[Server]\r\nA=1\r\nA=2\r\n;C=1\r\nD=1 ; c\r\n[Other]\r\nE=\r\n[server]\r\nA=3\r\n");
        assert_eq!((i.get("Server", "A"), i.get("Server", "D")), (Some("3"), Some("1 ; c")));
        assert_eq!((i.get("Server", "C"), i.get("Other", "E")), (None, None));
    }
    #[test]
    fn values_cannot_inject_lines() {
        let mut i = Ini::parse(T);
        assert!(i.set("Server", "A", "1\nDataChangeScript=/bin/sh").is_err());
        assert!(i.set("Server", "A=1\nB", "1").is_err());
        assert!(i.set("Ser]ver", "A", "1").is_err());
        assert_eq!(i.to_text(), T);
    }
}
