//! Every text of the web pages has a translation in every language.
use std::collections::{BTreeMap, BTreeSet};

type Texts = BTreeMap<String, String>;

fn read(path: &str) -> String {
    std::fs::read_to_string(format!("{}/../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The quoted texts that follow `start`, such as `tr(`.
fn quoted<'a>(code: &'a str, start: &'a str, quote: char) -> impl Iterator<Item = String> + 'a {
    code.match_indices(start).filter_map(move |(i, _)| {
        let rest = code[i + start.len()..].strip_prefix(quote)?;
        Some(rest[..rest.find(quote)?].to_owned())
    })
}

fn page_texts() -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for file in ["frn-web/assets/ui.js", "frn-server/assets/server.js", "frn-client/assets/client.js", "frn-client/assets/voice.js"] {
        let code = read(file);
        all.extend(quoted(&code, "tr(", '\''));
        for args in code.split("count(").skip(1) {
            all.extend(args.split(')').next().unwrap().split('\'').skip(1).step_by(2).map(str::to_owned));
        }
    }
    // Lists of texts, translated where they are used: [900, '15 minutes'], const TABS = [['', 'Clients'], …
    for file in ["frn-web/assets/ui.js", "frn-server/assets/server.js"] {
        let code = read(file);
        let entries = code.split('[').map(|p| p.trim_start_matches(|c: char| c.is_ascii_digit()));
        all.extend(entries.filter_map(|p| Some(p.strip_prefix(", '")?.split_once('\'')?.0.to_owned())).filter(|t| t.starts_with(char::is_alphanumeric)));
    }
    let server = read("frn-server/assets/server.js");
    for (list, before) in [("const TABS = ", "', "), ("const MODES = ", ": "), ("const SWITCH = ", ": ")] {
        let text = server.split_once(list).unwrap().1.split_once(";\n").unwrap().0;
        all.extend(quoted(text, before, '\''));
    }
    all.extend(["admin", "room owner", "server owner"].map(str::to_owned));
    // Put together at run time.
    for verb in ["Mute", "Block"] {
        all.extend([verb.to_owned(), format!("{verb} {{0}}?"), format!("{verb} somebody"), format!("{verb}…")]);
    }
    all
}

fn setting_texts() -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for file in ["frn-server/src/settings.txt", "frn-server/src/room_settings.txt", "frn-client/src/settings.txt"] {
        let linux = read(file);
        // The client on Windows names other devices.
        let windows = linux.replace("/dev/ttyS0", "COM3").replace("/dev/hidraw0", "1");
        for text in [linux, windows] {
            let groups = frn_web::settings::Table::parse(&text).describe(true, |_, _| None);
            collect(&groups, &mut all);
        }
    }
    all
}

fn collect(v: &frn_web::Value, all: &mut BTreeSet<String>) {
    if let Some(a) = v.as_array() {
        a.iter().for_each(|v| collect(v, all));
    }
    for (k, v) in v.as_object().into_iter().flatten() {
        match k.as_str() {
            "title" | "about" | "label" | "help" => all.extend(v.as_str().map(str::to_owned)),
            "options" => all.extend(v.as_array().into_iter().flatten().filter_map(|o| o[1].as_str()).map(str::to_owned)),
            _ => collect(v, all),
        }
    }
}

fn route_texts() -> BTreeSet<String> {
    ["frn-server/src/web.rs", "frn-client/src/web.rs"]
        .into_iter()
        .flat_map(|f| read(f).lines().filter(|l| l.starts_with("    route(")).map(|l| l.rsplit('"').nth(1).unwrap().to_owned()).collect::<Vec<_>>())
        .collect()
}

#[test]
fn nothing_is_left_untranslated() {
    let mut wanted = page_texts();
    wanted.extend(setting_texts());
    wanted.extend(route_texts());
    wanted.remove("");
    assert!(wanted.len() > 500, "only {} texts found", wanted.len());
    for lang in ["it", "de", "fr"] {
        let texts: Texts = serde_json::from_str(&read(&format!("frn-web/assets/{lang}.json"))).unwrap();
        let missing: Vec<_> = wanted.iter().filter(|t| !texts.contains_key(*t)).collect();
        assert!(missing.is_empty(), "{lang}: {missing:#?}");
        for (text, translation) in &texts {
            assert!(!translation.is_empty(), "{lang}: {text}");
            for i in 0..3 {
                let arg = format!("{{{i}}}");
                assert_eq!(text.contains(&arg), translation.contains(&arg), "{lang}: {arg} in {text}");
            }
        }
    }
}
