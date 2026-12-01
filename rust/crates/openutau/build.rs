use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let app_dir = manifest_dir.join("../../../OpenUtau");
    let strings_dir = app_dir.join("Strings");
    println!("cargo:rerun-if-changed={}", strings_dir.display());
    println!("cargo:rerun-if-changed={}", app_dir.join("App.axaml").display());

    let mut tables = BTreeMap::new();
    for entry in fs::read_dir(&strings_dir).expect("OpenUtau/Strings not found") {
        let path = entry.unwrap().path();
        let Some(language) = language_of(&path) else {
            continue;
        };
        println!("cargo:rerun-if-changed={}", path.display());
        let text = fs::read_to_string(&path).unwrap();
        tables.insert(language, parse_resource_strings(&text));
    }
    let registered = registered_languages(&fs::read_to_string(app_dir.join("App.axaml")).unwrap());

    let mut out = String::new();
    writeln!(out, "pub static REGISTERED_LANGUAGES: &[&str] = &{registered:?};").unwrap();
    writeln!(out, "pub static TABLES: &[(&str, &[(&str, &str)])] = &[").unwrap();
    for (language, entries) in &tables {
        writeln!(out, "    ({language:?}, &[").unwrap();
        for (key, value) in entries {
            writeln!(out, "        ({key:?}, {value:?}),").unwrap();
        }
        writeln!(out, "    ]),").unwrap();
    }
    writeln!(out, "];").unwrap();
    let out_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("strings.rs");
    fs::write(out_path, out).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = app_dir.join("Assets/open-utau.ico");
        println!("cargo:rerun-if-changed={}", icon.display());
        let rc_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("openutau.rc");
        let icon_path = icon.canonicalize().unwrap().to_string_lossy().replace('\\', "/");
        let icon_path = icon_path.strip_prefix("//?/").unwrap_or(&icon_path).to_string();
        // gpui loads the window icon from resource id 1 of the executable.
        fs::write(&rc_path, format!("1 ICON \"{icon_path}\"\n")).unwrap();
        embed_resource::compile(&rc_path, embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}

fn language_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_prefix("Strings")?.strip_suffix(".axaml")?;
    if stem.is_empty() {
        Some("en-US".into())
    } else {
        stem.strip_prefix('.').map(str::to_string)
    }
}

fn registered_languages(app_axaml: &str) -> Vec<String> {
    let mut languages = Vec::new();
    let mut rest = app_axaml;
    while let Some(start) = rest.find("x:Key=\"strings-") {
        rest = &rest[start + "x:Key=\"strings-".len()..];
        let end = rest.find('"').unwrap();
        languages.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    languages
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Reads every `<system:String x:Key="...">` and `<FontFamily x:Key="...">` resource.
fn parse_resource_strings(text: &str) -> BTreeMap<String, String> {
    let text = strip_comments(text);
    let mut entries = BTreeMap::new();
    let mut rest = text.as_str();
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let tag_end = rest.find('>').unwrap();
        let tag = &rest[..tag_end];
        let element = tag.split_whitespace().next().unwrap_or("");
        if !(element == "system:String" || element == "FontFamily") || tag.ends_with('/') {
            continue;
        }
        let Some(key) = attribute(tag, "x:Key") else {
            continue;
        };
        let body = &rest[tag_end + 1..];
        let close = format!("</{element}>");
        let body_end = body.find(&close).unwrap();
        entries.insert(key, unescape_xml(&body[..body_end]));
        rest = &body[body_end + close.len()..];
    }
    entries
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let end = tag[start..].find('"')?;
    Some(unescape_xml(&tag[start..start + end]))
}

fn unescape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let Some(semi) = rest[amp..].find(';') else {
            out.push_str(&rest[amp..]);
            return out;
        };
        let entity = &rest[amp + 1..amp + semi];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") => u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32),
            _ if entity.starts_with('#') => entity[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&rest[amp..amp + semi + 1]),
        }
        rest = &rest[amp + semi + 1..];
    }
    out.push_str(rest);
    out
}
