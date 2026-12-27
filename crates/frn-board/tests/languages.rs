//! Every text of the page, and every error it can show, has a translation.
use frn_board::settings::{Kind, FIELDS};
use std::collections::{BTreeMap, BTreeSet};

/// The texts in quotes right after `start`.
fn after<'a>(code: &'a str, start: &'a str) -> impl Iterator<Item = String> + 'a {
    code.match_indices(start).filter_map(move |(i, _)| {
        let rest = code[i + start.len()..].trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        Some(rest[1..].split(quote).next()?.to_owned())
    })
}

fn wanted() -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let page = include_str!("../assets/page.js");
    // The last two are lists of an address or name and its text.
    for start in ["tr(", "button(", "field('old',", "field('new',", "field('again',", "radio_trouble ? ", "\n      ["] {
        all.extend(after(page, start));
    }
    all.extend(["Status", "Settings", "Board", "The radio is heard in the room", "The radio receives", "Connecting …", "Log in"].map(str::to_owned));
    for f in FIELDS.iter().filter(|f| f.kind != Kind::Hidden) {
        all.extend([f.group.to_owned(), f.label.to_owned()]);
        if let Kind::Choice(l) = f.kind {
            all.extend(l.iter().filter(|c| c.chars().all(|c| c.is_ascii_lowercase() || c == '-')).map(|c| (*c).to_owned()));
        }
    }
    for code in [
        include_str!("../src/web.rs"),
        include_str!("../src/settings.rs"),
        include_str!("../src/radio.rs"),
        include_str!("../src/frn.rs"),
        include_str!("../../../firmware/src/texts.rs"),
    ] {
        let code = code.split("#[cfg(test)]").next().unwrap();
        for quoted in code.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(|l| l.split('"').skip(1).step_by(2)) {
            // Sentences, in contrast to names and pieces of the protocol.
            let mut c = quoted.chars();
            let sentence = c.next().is_some_and(char::is_uppercase) && c.next().is_some_and(|c| c.is_lowercase() || c == ' ');
            if sentence && quoted.contains(' ') && !quoted.contains(['{', ':', '\\']) {
                all.insert(quoted.to_owned());
            }
        }
    }
    all.remove("");
    all
}

#[test]
fn nothing_is_left_untranslated() {
    let wanted = wanted();
    assert!(wanted.len() > 150, "only {} texts found", wanted.len());
    let mut missing = BTreeSet::new();
    for (lang, text) in [
        ("it", include_str!("../assets/it.json")),
        ("de", include_str!("../assets/de.json")),
        ("fr", include_str!("../assets/fr.json")),
    ] {
        let t: BTreeMap<String, String> = serde_json::from_str(text).unwrap();
        missing.extend(wanted.iter().filter(|w| !t.contains_key(*w)).cloned());
        for (k, v) in &t {
            assert!(!v.is_empty() && k.contains("{0}") == v.contains("{0}"), "{lang}: {k}");
            assert!(wanted.contains(k), "{lang}: no longer used: {k}");
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}
