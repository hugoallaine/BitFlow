//! Traduction de l'interface. Le texte français sert de clé : `t("Films")`.
//! Les traductions sont dans `app/i18n/<code>.json` ({"texte français": "traduction"}) ;
//! une clé absente reste en français. Langue : choix du compte (mis en cache sur l'appareil), sinon navigateur.
//! La langue est un signal global : les composants qui affichent du texte se redessinent quand elle change,
//! sans recharger la page (lecture en cours et séance partagée continuent).
use std::{cell::RefCell, collections::HashMap};

use dioxus::prelude::*;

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

static LANG: GlobalSignal<&'static str> = Signal::global(detect);

thread_local! {
    /// Dictionnaires déjà chargés, par langue.
    static DICTS: RefCell<HashMap<&'static str, &'static HashMap<&'static str, &'static str>>> = RefCell::default();
}

fn supported(code: &str) -> Option<&'static str> {
    UI_LANGS.iter().map(|(k, _)| *k).find(|k| *k == code)
}

fn detect() -> &'static str {
    let browser = web_sys::window().and_then(|w| w.navigator().language()).unwrap_or_default();
    crate::api::setting(CACHE_KEY)
        .and_then(|c| supported(&c))
        .or_else(|| supported(browser.get(..2).unwrap_or_default()))
        .unwrap_or("en")
}

/// Code de la langue affichée (fr, en, de…). Lu pendant le rendu, il abonne le composant aux changements.
pub fn lang() -> &'static str {
    *LANG.read()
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

/// Change de langue : mémorisée sur l'appareil, textes redessinés sur place.
pub fn switch(code: &str) {
    if let Some(code) = supported(code).filter(|c| *c != *LANG.peek()) {
        crate::api::set_setting(CACHE_KEY, code);
        *LANG.write() = code;
    }
}

/// Langue enregistrée sur le compte, appliquée si elle diffère de celle de l'appareil.
pub fn apply_account(code: Option<&str>) {
    if let Some(c) = code {
        switch(c);
    }
}

fn dict(code: &'static str) -> &'static HashMap<&'static str, &'static str> {
    DICTS.with(|d| {
        *d.borrow_mut().entry(code).or_insert_with(|| {
            let raw = TABLES.iter().find(|(k, _)| *k == code).map(|(_, j)| *j).unwrap_or("{}");
            let m: HashMap<String, String> = serde_json::from_str(raw).unwrap_or_default();
            // Construit une fois par langue, vit autant que la page.
            Box::leak(Box::new(m.into_iter().map(|(k, v)| (&*k.leak(), &*v.leak())).collect()))
        })
    })
}

/// Traduit un texte de l'interface.
pub fn t(fr: &'static str) -> &'static str {
    let code = lang();
    if code == "fr" {
        return fr;
    }
    dict(code).get(fr).copied().filter(|s| !s.is_empty()).unwrap_or(fr)
}

/// Traduit un texte à trous `{0}`, `{1}`… (l'ordre peut changer selon la langue).
pub fn tf(fr: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let mut s = t(fr).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), &a.to_string());
    }
    s
}
