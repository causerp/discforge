//! Compile-time-embedded JSON translations.
//!
//! Locale files are included with `include_str!`, parsed once, and kept in
//! static maps. Missing keys fall back to English (en-US), then to the key.

use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Language {
    DeDe,
    #[default]
    EnUs,
    EsEs,
    FrFr,
    PtBr,
    RuRu,
    ZhCn,
}

impl Language {
    pub const ALL: &'static [Self] = &[
        Self::EnUs,
        Self::DeDe,
        Self::EsEs,
        Self::FrFr,
        Self::PtBr,
        Self::RuRu,
        Self::ZhCn,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::DeDe => "de-DE",
            Self::EnUs => "en-US",
            Self::EsEs => "es-ES",
            Self::FrFr => "fr-FR",
            Self::PtBr => "pt-BR",
            Self::RuRu => "ru-RU",
            Self::ZhCn => "zh-CN",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DeDe => "Deutsch",
            Self::EnUs => "English",
            Self::EsEs => "Español",
            Self::FrFr => "Français",
            Self::PtBr => "Português (Brasil)",
            Self::RuRu => "Русский",
            Self::ZhCn => "简体中文",
        }
    }

    pub fn from_config(value: &str) -> Option<Self> {
        Self::from_locale(&value.trim().to_ascii_lowercase())
    }

    pub fn detect() -> Self {
        let value = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_MESSAGES"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        Self::from_locale(&value).unwrap_or(Self::EnUs)
    }

    fn from_locale(value: &str) -> Option<Self> {
        let value = value.split('.').next().unwrap_or(value).replace('_', "-");
        if value == "de" || value.starts_with("de-") {
            return Some(Self::DeDe);
        }
        if value == "en" || value.starts_with("en-") {
            return Some(Self::EnUs);
        }
        if value == "es" || value.starts_with("es-") {
            return Some(Self::EsEs);
        }
        if value == "fr" || value.starts_with("fr-") {
            return Some(Self::FrFr);
        }
        if value == "pt" || value.starts_with("pt-") {
            return Some(Self::PtBr);
        }
        if value == "ru" || value.starts_with("ru-") {
            return Some(Self::RuRu);
        }
        if value == "zh"
            || value.starts_with("zh-cn")
            || value.starts_with("zh-hans")
            || value.starts_with("zh-sg")
        {
            return Some(Self::ZhCn);
        }
        None
    }
}

#[derive(Clone, Copy)]
pub struct I18n {
    lang: Language,
    map: &'static HashMap<String, String>,
    fallback: &'static HashMap<String, String>,
}

impl I18n {
    pub fn new(lang: Language) -> Self {
        Self {
            lang,
            map: catalog(lang),
            fallback: catalog(Language::EnUs),
        }
    }

    pub const fn lang(self) -> Language {
        self.lang
    }

    pub fn set_lang(&mut self, lang: Language) {
        self.lang = lang;
        self.map = catalog(lang);
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(value) = self.map.get(key) {
            return value;
        }
        if let Some(value) = self.fallback.get(key) {
            return value;
        }
        key
    }
}

fn catalog(lang: Language) -> &'static HashMap<String, String> {
    static DE: OnceLock<HashMap<String, String>> = OnceLock::new();
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    static ES: OnceLock<HashMap<String, String>> = OnceLock::new();
    static FR: OnceLock<HashMap<String, String>> = OnceLock::new();
    static PT: OnceLock<HashMap<String, String>> = OnceLock::new();
    static RU: OnceLock<HashMap<String, String>> = OnceLock::new();
    static ZH: OnceLock<HashMap<String, String>> = OnceLock::new();
    match lang {
        Language::DeDe => DE.get_or_init(|| parse(DE_JSON)),
        Language::EnUs => EN.get_or_init(|| parse(EN_JSON)),
        Language::EsEs => ES.get_or_init(|| parse(ES_JSON)),
        Language::FrFr => FR.get_or_init(|| parse(FR_JSON)),
        Language::PtBr => PT.get_or_init(|| parse(PT_JSON)),
        Language::RuRu => RU.get_or_init(|| parse(RU_JSON)),
        Language::ZhCn => ZH.get_or_init(|| parse(ZH_JSON)),
    }
}

fn parse(json: &str) -> HashMap<String, String> {
    serde_json::from_str(json).unwrap_or_default()
}

const DE_JSON: &str = include_str!("../locales/de-DE.json");
const EN_JSON: &str = include_str!("../locales/en-US.json");
const ES_JSON: &str = include_str!("../locales/es-ES.json");
const FR_JSON: &str = include_str!("../locales/fr-FR.json");
const PT_JSON: &str = include_str!("../locales/pt-BR.json");
const RU_JSON: &str = include_str!("../locales/ru-RU.json");
const ZH_JSON: &str = include_str!("../locales/zh-CN.json");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_have_the_same_keys() {
        let en = catalog(Language::EnUs);
        for language in Language::ALL {
            let catalog = catalog(*language);
            assert_eq!(
                catalog.len(),
                en.len(),
                "{} has a different key count",
                language.code()
            );
            for key in en.keys() {
                assert!(
                    catalog.contains_key(key),
                    "{} is missing {key}",
                    language.code()
                );
                assert!(
                    !catalog[key].trim().is_empty(),
                    "{} has an empty {key}",
                    language.code()
                );
            }
        }
    }

    #[test]
    fn english_is_the_fallback() {
        let i18n = I18n::new(Language::PtBr);
        assert_eq!(i18n.t("label.source"), "Origem");
        assert_eq!(i18n.t("does.not.exist"), "does.not.exist");
    }

    #[test]
    fn language_codes_roundtrip() {
        assert_eq!(Language::ALL[0], Language::EnUs);
        for language in Language::ALL {
            assert_eq!(Language::from_config(language.code()), Some(*language));
        }
        assert_eq!(Language::from_config("pt"), Some(Language::PtBr));
        assert_eq!(Language::from_config("de_DE"), Some(Language::DeDe));
        assert_eq!(Language::from_config("zh_CN.UTF-8"), Some(Language::ZhCn));
    }
}
