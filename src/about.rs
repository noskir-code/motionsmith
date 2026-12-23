//! About-box information, loaded from `about.ini` (embedded at build time).
//!
//! Format: one `Key = Value` per line, `#` starts a comment. `Name`,
//! `Version`, `Edition` and `Description` are shown prominently; all other
//! keys are listed in file order. Empty values are hidden.

use std::sync::OnceLock;

#[derive(Debug, Clone, Default)]
pub struct About {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub description: String,
    /// Remaining fields, in file order (empty values removed).
    pub fields: Vec<(String, String)>,
}

const SOURCE: &str = include_str!("../about.ini");

pub fn parse(src: &str) -> About {
    let mut a = About::default();
    for line in src.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim().to_string());
        match k.to_ascii_lowercase().as_str() {
            "name" => a.name = v,
            "version" => a.version = v,
            "edition" => a.edition = v,
            "description" => a.description = v,
            _ if !v.is_empty() => a.fields.push((k.to_string(), v)),
            _ => {}
        }
    }
    if a.name.is_empty() {
        a.name = "Motionsmith".into();
    }
    if a.version.is_empty() {
        a.version = env!("CARGO_PKG_VERSION").into();
    }
    a
}

pub fn about() -> &'static About {
    static ABOUT: OnceLock<About> = OnceLock::new();
    ABOUT.get_or_init(|| parse(SOURCE))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_ini() {
        let a = parse("# c\nName = X\nVersion =\nCreator = me\nRelease Date =\nLicense = MIT = yes\n");
        assert_eq!(a.name, "X");
        assert!(!a.version.is_empty());
        assert_eq!(a.fields, vec![("Creator".into(), "me".into()), ("License".into(), "MIT = yes".into())]);
        assert!(!super::about().name.is_empty());
    }
}
