//! « Regarder ensemble » côté client : flux d'état du serveur, invitations, recalage de la lecture.
//! Chaque lecteur compare sa position à celle attendue et se recale ; sous-titres et audio restent locaux.
use std::cell::Cell;

use bitflow_shared::{Friends, PartyEvent, PartySync};
use dioxus::prelude::*;

use crate::{Route, api, i18n::t, icons::{self as ic, icon}};

/// Flux SSE -> Rust. Après une erreur (déconnexion, page de connexion), nouvel essai 5 s plus tard.
const FEED_JS: &str = r#"
const open = () => {
  const es = new EventSource('/api/party/events');
  es.onmessage = e => dioxus.send(e.data);
  es.onerror = () => { es.close(); setTimeout(open, 5000); };
};
open();
await new Promise(() => {});
"#;

thread_local! {
    /// Horloge du serveur - horloge locale (ms).
    static OFFSET: Cell<f64> = const { Cell::new(0.0) };
    /// Dernier média de séance déjà suivi : on ne ramène pas au lecteur quelqu'un qui l'a quitté.
    /// `None` tant qu'aucun état n'est reçu : au chargement de la page, on note sans naviguer.
    static FOLLOWED: Cell<Option<Option<(u64, i64)>>> = const { Cell::new(None) };
}

/// À appeler dans `App` : fournit le contexte `Signal<PartyEvent>` et l'alimente.
pub fn use_feed() {
    let mut ev = use_context_provider(|| Signal::new(PartyEvent::default()));
    use_future(move || async move {
        let mut feed = document::eval(FEED_JS);
        while let Ok(s) = feed.recv::<String>().await {
            if let Ok(e) = serde_json::from_str::<PartyEvent>(&s) {
                OFFSET.set(e.now - js_sys::Date::now());
                ev.set(e);
            }
        }
    });
}

fn server_now() -> f64 {
    js_sys::Date::now() + OFFSET.get()
}

/// Position attendue à cet instant.
pub fn expected(s: &PartySync) -> f64 {
    if s.playing { s.pos + (server_now() - s.at).max(0.0) / 1000.0 * s.speed() } else { s.pos }
}

/// Partage un nouvel état : appliqué tout de suite ici (le recalage ne le contredit pas), puis envoyé.
pub fn share(mut ev: Signal<PartyEvent>, s: PartySync) {
    let me = ev.peek().me;
    let mut w = ev.write();
    let Some(p) = w.party.as_mut().map(|p| &mut p.state) else { return };
    *p = PartySync { at: server_now(), by: me, rev: p.rev, ..s.clone() };
    drop(w);
    spawn(async move {
        let _ = api::put::<()>("/api/party/sync", &s).await;
    });
}

/// Recalage d'un lecteur : renvoie (lecture voulue si différente, position voulue si trop d'écart).
/// `last` limite les déplacements à un toutes les 3 s, le temps que le précédent prenne effet.
/// `tolerance` : écart accepté (s) ; plus large en vidéo, où un déplacement peut relancer le transcodage.
pub fn correction(s: &PartySync, t: f64, paused: bool, tolerance: f64, last: &mut f64) -> (Option<bool>, Option<f64>) {
    let want = expected(s);
    let now = js_sys::Date::now();
    let seek = ((want - t).abs() > tolerance && now - *last > 3000.0).then(|| {
        *last = now;
        want
    });
    ((s.playing == paused).then_some(s.playing), seek)
}

/// Ramène au lecteur quand un autre membre lance un film ou un épisode (monté dans `Shell` et le lecteur).
#[component]
pub fn PartyFollow() -> Element {
    let ev = use_context::<Signal<PartyEvent>>();
    use_effect(move || {
        let e = ev.read();
        if e.me == 0 {
            return; // flux pas encore reçu
        }
        let key = e.party.as_ref().and_then(|p| p.state.item.map(|i| (p.id, i)));
        let Some(seen) = FOLLOWED.replace(Some(key)) else { return };
        let Some(p) = e.party.as_ref().filter(|_| seen != key) else { return };
        let here = web_sys::window().and_then(|w| w.location().pathname().ok()).unwrap_or_default();
        if let Some(id) = p.state.item
            && p.state.by != e.me
            && here != format!("/play/{id}")
        {
            navigator().push(Route::Play { id });
        }
    });
    rsx! {}
}

/// Noms des autres membres, pour l'affichage.
pub fn others(e: &PartyEvent) -> Option<String> {
    let p = e.party.as_ref()?;
    let names: Vec<&str> = p.members.iter().filter(|m| m.id != e.me).map(|m| m.name.as_str()).collect();
    Some(if names.is_empty() { t("en attente…").into() } else { names.join(", ") })
}

/// Incrémenté après chaque changement d'amitié pour rafraîchir le point de l'en-tête.
pub static FRIENDS_REV: GlobalSignal<u32> = Signal::global(|| 0);

/// En-tête : bouton d'invitation, séance en cours et invitations reçues.
#[component]
pub fn PartyBar() -> Element {
    let ev = use_context::<Signal<PartyEvent>>();
    let mut open = use_signal(|| false);
    let mut members = use_signal(|| false);
    // Demandes d'ami reçues : point sur l'icône, relu au chargement et après chaque action dans Paramètres.
    let requests = use_resource(|| {
        FRIENDS_REV();
        api::get::<Friends>("/api/friends")
    });
    let pending = matches!(&*requests.read(), Some(Ok(f)) if !f.incoming.is_empty());
    // Un clic hors de l'icône et de la liste ferme la liste.
    use_effect(move || {
        if members() {
            spawn(async move {
                let mut js = document::eval(
                    "await new Promise(r => { const f = e => { if (!e.target.closest('.party-wrap')) { document.removeEventListener('pointerdown', f, true); r(); } }; document.addEventListener('pointerdown', f, true); }); dioxus.send(true);",
                );
                if js.recv::<bool>().await.is_ok() {
                    members.set(false);
                }
            });
        }
    });
    let e = ev.read();
    let active = e.party.is_some();
    rsx! {
        div { class: "party-wrap",
            button {
                class: if active { "top-icon on" } else { "top-icon" },
                title: if active { t("Lecture synchronisée") } else { t("Regarder ensemble") },
                onclick: move |_| if active { members.toggle() } else { open.set(true) },
                {icon(ic::GROUP)}
                if pending {
                    span { class: "dot" }
                }
            }
            if active && members() {
                div { class: "party-pop panel",
                    h4 { {t("Regarder ensemble")} }
                    ul {
                        for m in e.party.iter().flat_map(|p| p.members.iter()).cloned() {
                            li { key: "{m.id}",
                                span { class: "avatar", "{m.name.chars().next().unwrap_or('?').to_uppercase()}" }
                                span { class: "name", title: "{m.name}", "{m.name}" }
                                if m.id == e.me {
                                    small { class: "muted", {t("vous")} }
                                }
                            }
                        }
                    }
                    div { class: "actions",
                        button { class: "btn", onclick: move |_| { members.set(false); open.set(true); }, {icon(ic::ADD)} {t("Inviter")} }
                        button {
                            class: "btn",
                            onclick: move |_| async move {
                                members.set(false);
                                let _ = api::post::<()>("/api/party/leave", &()).await;
                            },
                            {icon(ic::CLOSE)}
                            {t("Quitter la séance")}
                        }
                    }
                }
            }
            if pending && !active && !open() {
                Link { class: "party-hint", to: Route::Settings {}, {t("Nouvelle demande d'ami")} }
            }
        }
        if !e.invites.is_empty() {
            div { class: "party-invites",
                for inv in e.invites.iter().cloned() {
                    div { key: "{inv.party}", class: "panel party-invite",
                        span { b { "{inv.from}" } {t(" t'invite à regarder ensemble.")} }
                        div {
                            button {
                                class: "btn primary",
                                onclick: move |_| async move {
                                    let _ = api::post::<()>(&format!("/api/party/{}/join", inv.party), &()).await;
                                },
                                {t("Rejoindre")}
                            }
                            button {
                                class: "btn",
                                onclick: move |_| async move {
                                    let _ = api::post::<()>(&format!("/api/party/{}/decline", inv.party), &()).await;
                                },
                                {t("Refuser")}
                            }
                        }
                    }
                }
            }
        }
        if open() {
            InviteDialog { on_close: move |_| open.set(false) }
        }
    }
}

#[component]
fn InviteDialog(on_close: EventHandler<()>) -> Element {
    let ev = use_context::<Signal<PartyEvent>>();
    let friends = use_resource(|| api::get::<Friends>("/api/friends"));
    let mut picked = use_signal(Vec::<i64>::new);
    let mut error = use_signal(String::new);
    let me = ev.read().me;
    let inside: Vec<i64> = ev.read().party.iter().flat_map(|p| p.members.iter().map(|m| m.id)).collect();
    rsx! {
        div { class: "dialog-bg", onclick: move |_| on_close.call(()),
            section { class: "panel dialog", onclick: move |e| e.stop_propagation(),
                h2 { {t("Regarder ensemble")} }
                p { class: "muted small",
                    {t("Films, séries et musique restent au même instant pour tout le monde : lecture, pause et déplacements sont partagés. Chacun choisit ses sous-titres et sa langue.")}
                }
                div { class: "pl-pick",
                    match &*friends.read_unchecked() {
                        Some(Ok(f)) if f.friends.is_empty() => rsx! {
                            p { class: "muted", {t("Seuls vos amis peuvent être invités. Ajoutez-en dans les paramètres.")} }
                            Link { class: "btn", to: Route::Settings {}, onclick: move |_| on_close.call(()), {t("Gérer mes amis")} }
                        },
                        Some(Ok(f)) => rsx! {
                            for u in f.friends.iter().filter(|u| u.id != me && !inside.contains(&u.id)).cloned() {
                                label { key: "{u.id}", class: "pl-opt",
                                    input {
                                        r#type: "checkbox",
                                        checked: picked.read().contains(&u.id),
                                        onchange: move |_| {
                                            let mut p = picked.write();
                                            if let Some(i) = p.iter().position(|x| *x == u.id) { p.remove(i); } else { p.push(u.id); }
                                        },
                                    }
                                    span { "{u.name}" }
                                }
                            }
                        },
                        Some(Err(e)) => rsx! { p { class: "error", "{e}" } },
                        None => rsx! { div { class: "loading" } },
                    }
                }
                if !error().is_empty() {
                    p { class: "error", "{error}" }
                }
                div { class: "actions",
                    button {
                        class: "btn primary",
                        disabled: picked.read().is_empty(),
                        onclick: move |_| async move {
                            match api::post::<()>("/api/party", &serde_json::json!({ "invite": picked() })).await {
                                Ok(()) => on_close.call(()),
                                Err(e) => error.set(e),
                            }
                        },
                        {icon(ic::GROUP)}
                        {t("Inviter")}
                    }
                    button { class: "btn", onclick: move |_| on_close.call(()), {t("Annuler")} }
                }
            }
        }
    }
}
