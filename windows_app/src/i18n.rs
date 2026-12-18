use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
];

const CATALOGS: &[(&str, &str, &str)] = &[
    (
        "en",
        include_str!("../../translations/en.json"),
        include_str!("../../translations/extra/en.json"),
    ),
    (
        "de",
        include_str!("../../translations/de.json"),
        include_str!("../../translations/extra/de.json"),
    ),
    (
        "fr",
        include_str!("../../translations/fr.json"),
        include_str!("../../translations/extra/fr.json"),
    ),
    (
        "es",
        include_str!("../../translations/es.json"),
        include_str!("../../translations/extra/es.json"),
    ),
    (
        "it",
        include_str!("../../translations/it.json"),
        include_str!("../../translations/extra/it.json"),
    ),
    (
        "pt",
        include_str!("../../translations/pt.json"),
        include_str!("../../translations/extra/pt.json"),
    ),
    (
        "nl",
        include_str!("../../translations/nl.json"),
        include_str!("../../translations/extra/nl.json"),
    ),
    (
        "pl",
        include_str!("../../translations/pl.json"),
        include_str!("../../translations/extra/pl.json"),
    ),
];

fn tables() -> &'static HashMap<String, HashMap<String, String>> {
    static TABLES: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut out = HashMap::new();
        for &(code, main_json, extra_json) in CATALOGS {
            let mut map: HashMap<String, String> =
                serde_json::from_str(main_json).unwrap_or_default();
            if let Ok(extra) = serde_json::from_str::<HashMap<String, String>>(extra_json) {
                map.extend(extra);
            }
            out.insert(code.to_string(), map);
        }
        out
    })
}

fn active_code() -> &'static RwLock<String> {
    static ACTIVE: OnceLock<RwLock<String>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(detect_system_code().to_string()))
}

pub fn detect_system_code() -> &'static str {
    if let Some(locale) = sys_locale::get_locale() {
        let prefix = locale
            .split(['-', '_'])
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        for &(code, _) in LANGUAGES {
            if code == prefix {
                return code;
            }
        }
    }
    "en"
}

pub fn system_language_name() -> &'static str {
    let code = detect_system_code();
    LANGUAGES
        .iter()
        .find(|&&(c, _)| c == code)
        .map(|&(_, name)| name)
        .unwrap_or("English")
}

pub fn set_language(setting: &str) {
    let resolved = if setting == "system" {
        detect_system_code().to_string()
    } else if LANGUAGES.iter().any(|&(c, _)| c == setting) {
        setting.to_string()
    } else {
        "en".to_string()
    };
    if let Ok(mut guard) = active_code().write() {
        *guard = resolved;
    }
}

pub fn tr(key: &str) -> String {
    let code = active_code()
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "en".to_string());
    let all = tables();
    if let Some(val) = all.get(&code).and_then(|m| m.get(key)) {
        return val.clone();
    }
    if let Some(val) = all.get("en").and_then(|m| m.get(key)) {
        return val.clone();
    }
    key.to_string()
}

pub fn trf(key: &str, args: &[&str]) -> String {
    let mut s = tr(key);
    for (idx, val) in args.iter().enumerate() {
        s = s.replace(&format!("{{{idx}}}"), val);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_translations_and_placeholders() {
        set_language("de");
        assert_eq!(tr("Settings"), "Einstellungen");
        assert_eq!(trf("{0} items", &["3"]), "3 items");
        set_language("en");
        assert_eq!(tr("Settings"), "Settings");
        assert_eq!(tr("unknown-key"), "unknown-key");
    }
}
