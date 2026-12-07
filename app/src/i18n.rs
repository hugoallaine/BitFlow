//! Traduction de l'interface. Le texte français sert de clé : `t("Films")`.
//! Les traductions sont dans `app/i18n/<code>.json` ({"texte français": "traduction"}) ;
//! une clé absente reste en français. Langue : choix du compte (mis en cache sur l'appareil), sinon navigateur.
use std::{cell::OnceCell, collections::HashMap};

pub use bitflow_shared::UI_LANGS;

const CACHE_KEY: &str = "bitflow.lang";

const TABLES: &[(&str, &str)] = &[
    ("en", include_str!("../i18n/en.json")),
    ("de", include_str!("../i18n/de.json")),
    ("it", include_str!("../i18n/it.json")),
    ("es", include_str!("../i18n/es.json")),
    ("pt", include_str!("../i18n/pt.json")),
    ("ko", include_str!("../i18n/ko.json")),
    ("ja", include_str!("../i18n/ja.json")),
    ("zh", include_str!("../i18n/zh.json")),
];

thread_local! {
    static LANG: OnceCell<&'static str> = const { OnceCell::new() };
    static DICT: OnceCell<&'static HashMap<&'static str, &'static str>> = const { OnceCell::new() };
}

fn supported(code: &str) -> Option<&'static str> {
    UI_LANGS.iter().map(|(k, _)| *k).find(|k| *k == code)
}

/// Code de la langue affichée (fr, en, de…).
pub fn lang() -> &'static str {
    LANG.with(|l| {
        *l.get_or_init(|| {
            let browser = web_sys::window().and_then(|w| w.navigator().language()).unwrap_or_default();
            crate::api::setting(CACHE_KEY)
                .and_then(|c| supported(&c))
                .or_else(|| supported(browser.get(..2).unwrap_or_default()))
                .unwrap_or("en")
        })
    })
}

/// Locale pour `Intl` / `toLocaleString` (dates, nombres).
pub fn locale() -> &'static str {
    match lang() {
        "fr" => "fr-FR",
        "de" => "de-DE",
        "it" => "it-IT",
        "es" => "es-ES",
        "pt" => "pt-PT",
        "ko" => "ko-KR",
        "ja" => "ja-JP",
        "zh" => "zh-CN",
        _ => "en-GB",
    }
}

/// Change de langue : mémorisée sur l'appareil, puis page rechargée (tous les textes sont recalculés).
pub fn switch(code: &str) {
    if supported(code).is_some() && code != lang() {
        crate::api::set_setting(CACHE_KEY, code);
        if let Some(w) = web_sys::window() {
            let _ = w.location().reload();
        }
    }
}

/// Langue enregistrée sur le compte, appliquée si elle diffère de celle de l'appareil.
pub fn apply_account(code: Option<&str>) {
    if let Some(c) = code {
        switch(c);
    }
}

fn dict() -> &'static HashMap<&'static str, &'static str> {
    DICT.with(|d| {
        *d.get_or_init(|| {
            let raw = TABLES.iter().find(|(k, _)| *k == lang()).map(|(_, j)| *j).unwrap_or("{}");
            // Construit une fois, vit autant que la page.
            let m: HashMap<String, String> = serde_json::from_str(raw).unwrap_or_default();
            Box::leak(Box::new(m.into_iter().map(|(k, v)| (&*k.leak(), &*v.leak())).collect()))
        })
    })
}

/// Traduit un texte de l'interface.
pub fn t(fr: &'static str) -> &'static str {
    if lang() == "fr" {
        return fr;
    }
    dict().get(fr).copied().filter(|s| !s.is_empty()).unwrap_or(fr)
}

/// Traduit un texte à trous `{0}`, `{1}`… (l'ordre peut changer selon la langue).
pub fn tf(fr: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let mut s = t(fr).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), &a.to_string());
    }
    s
}
