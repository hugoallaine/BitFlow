//! « Regarder ensemble » : séances en mémoire, état poussé à chaque membre par SSE.
//! Le serveur ne fait que relayer l'état voulu (média, lecture/pause, position) ; chaque client s'y recale.
//! Sous-titres, piste audio et qualité restent propres à chaque appareil.
use std::{collections::HashMap, convert::Infallible, time::SystemTime};


use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, sse::{Event, KeepAlive, Sse}},
    routing::{get, post, put},
};
use bitflow_shared::{PartyEvent, PartyInvite, PartySync, PartyView, UserName};
use serde::Deserialize;
use tokio::sync::watch;

use crate::{App, R, auth::User, err};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/party", post(create))
        .route("/party/events", get(events))
        .route("/party/sync", put(sync))
        .route("/party/leave", post(leave))
        .route("/party/{id}/join", post(join))
        .route("/party/{id}/decline", post(decline))
}

#[derive(Default)]
pub struct Hub {
    next: u64,
    parties: HashMap<u64, Party>,
    /// Compte invité -> séances.
    invites: HashMap<i64, Vec<u64>>,
    feeds: HashMap<i64, watch::Sender<PartyEvent>>,
}

struct Party {
    host: String,
    members: Vec<UserName>,
    state: PartySync,
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

impl Hub {
    fn party_of(&self, user: i64) -> Option<u64> {
        self.parties.iter().find(|(_, p)| p.members.iter().any(|m| m.id == user)).map(|(id, _)| *id)
    }

    fn feed(&mut self, user: i64) -> &watch::Sender<PartyEvent> {
        self.feeds.entry(user).or_insert_with(|| watch::channel(PartyEvent { me: user, ..Default::default() }).0)
    }

    /// Recalcule et pousse la vue de `user`.
    fn publish(&mut self, user: i64) {
        let party = self.party_of(user).map(|id| {
            let p = &self.parties[&id];
            PartyView { id, members: p.members.clone(), state: p.state.clone() }
        });
        let invites = self.invites.get(&user).into_iter().flatten()
            .filter_map(|id| self.parties.get(id).map(|p| PartyInvite { party: *id, from: p.host.clone() }))
            .collect();
        self.feed(user).send_replace(PartyEvent { me: user, party, invites, now: 0.0 });
    }

    fn publish_party(&mut self, id: u64) {
        let ids: Vec<i64> = self.parties.get(&id).map(|p| p.members.iter().map(|m| m.id).collect()).unwrap_or_default();
        ids.into_iter().for_each(|u| self.publish(u));
    }

    /// Retire `user` de sa séance ; une séance vide disparaît avec ses invitations.
    fn leave(&mut self, user: i64) {
        let Some(id) = self.party_of(user) else { return };
        let p = self.parties.get_mut(&id).expect("séance");
        p.members.retain(|m| m.id != user);
        if p.members.is_empty() {
            self.parties.remove(&id);
            let invited: Vec<i64> = self.invites.iter().filter(|(_, v)| v.contains(&id)).map(|(u, _)| *u).collect();
            for u in invited {
                self.invites.entry(u).or_default().retain(|x| *x != id);
                self.publish(u);
            }
        } else {
            self.publish_party(id);
        }
        self.publish(user);
    }
}

async fn name_of(app: &App, id: i64) -> R<Option<String>> {
    Ok(sqlx::query_scalar("SELECT name FROM users WHERE id = ?").bind(id).fetch_optional(&app.db).await?)
}

async fn events(State(app): State<App>, u: User) -> impl IntoResponse {
    let rx = {
        let mut hub = app.party.lock().await;
        hub.publish(u.id);
        hub.feed(u.id).subscribe()
    };
    let stream = futures_util::stream::unfold((rx, true), |(mut rx, first)| async move {
        if !first {
            rx.changed().await.ok()?;
        }
        let mut ev = rx.borrow_and_update().clone();
        ev.now = now_ms(); // heure d'envoi : le client en déduit le décalage de son horloge
        Some((Ok::<_, Infallible>(Event::default().json_data(&ev).ok()?), (rx, false)))
    });
    // nginx bufferise sinon le flux et les changements arrivent par paquets.
    ([("x-accel-buffering", "no")], Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
struct Create {
    invite: Vec<i64>,
}

/// Invite des comptes ; crée la séance si l'utilisateur n'en a pas.
async fn create(State(app): State<App>, u: User, Json(c): Json<Create>) -> R<StatusCode> {
    let Some(me) = name_of(&app, u.id).await? else { return err(StatusCode::UNAUTHORIZED, "compte inconnu") };
    let mut guests = Vec::new();
    for id in c.invite.into_iter().filter(|id| *id != u.id) {
        if !crate::friends::are_friends(&app.db, u.id, id).await? {
            return err(StatusCode::FORBIDDEN, "seuls vos amis peuvent être invités");
        }
        guests.push(id);
    }
    let mut hub = app.party.lock().await;
    let id = match hub.party_of(u.id) {
        Some(id) => id,
        None => {
            hub.next += 1;
            let id = hub.next;
            hub.parties.insert(id, Party { host: me.clone(), members: vec![UserName { id: u.id, name: me }], state: PartySync::default() });
            id
        }
    };
    for g in guests {
        let v = hub.invites.entry(g).or_default();
        if !v.contains(&id) {
            v.push(id);
        }
        hub.publish(g);
    }
    hub.publish_party(id);
    Ok(StatusCode::NO_CONTENT)
}

async fn join(State(app): State<App>, u: User, Path(id): Path<u64>) -> R<StatusCode> {
    let Some(me) = name_of(&app, u.id).await? else { return err(StatusCode::UNAUTHORIZED, "compte inconnu") };
    let mut hub = app.party.lock().await;
    let invited = hub.invites.get(&u.id).is_some_and(|v| v.contains(&id));
    if !invited || !hub.parties.contains_key(&id) {
        return err(StatusCode::NOT_FOUND, "invitation expirée");
    }
    hub.invites.entry(u.id).or_default().retain(|x| *x != id);
    if hub.party_of(u.id) != Some(id) {
        hub.leave(u.id);
        hub.parties.get_mut(&id).expect("séance").members.push(UserName { id: u.id, name: me });
    }
    hub.publish_party(id);
    Ok(StatusCode::NO_CONTENT)
}

async fn decline(State(app): State<App>, u: User, Path(id): Path<u64>) -> StatusCode {
    let mut hub = app.party.lock().await;
    hub.invites.entry(u.id).or_default().retain(|x| *x != id);
    hub.publish(u.id);
    StatusCode::NO_CONTENT
}

async fn leave(State(app): State<App>, u: User) -> StatusCode {
    app.party.lock().await.leave(u.id);
    StatusCode::NO_CONTENT
}

/// Nouvel état voulu par un membre : horodaté par le serveur puis poussé à tous.
async fn sync(State(app): State<App>, u: User, Json(mut s): Json<PartySync>) -> R<StatusCode> {
    let mut hub = app.party.lock().await;
    let Some(id) = hub.party_of(u.id) else { return err(StatusCode::NOT_FOUND, "aucune séance en cours") };
    let p = hub.parties.get_mut(&id).expect("séance");
    s.rev = p.state.rev + 1;
    s.at = now_ms();
    s.by = u.id;
    s.pos = s.pos.max(0.0);
    p.state = s;
    hub.publish_party(id);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: i64) -> UserName {
        UserName { id, name: format!("u{id}") }
    }

    #[test]
    fn leave_cleans_up_empty_party_and_invites() {
        let mut hub = Hub::default();
        hub.parties.insert(1, Party { host: "u1".into(), members: vec![user(1), user(2)], state: PartySync::default() });
        hub.invites.insert(3, vec![1]);
        hub.leave(2);
        assert_eq!(hub.party_of(1), Some(1));
        assert_eq!(hub.feed(3).borrow().invites.len(), 0); // pas encore republié : la séance existe
        hub.publish(3);
        assert_eq!(hub.feed(3).borrow().invites.len(), 1);
        hub.leave(1);
        assert!(hub.parties.is_empty());
        assert!(hub.invites[&3].is_empty());
        assert!(hub.feed(3).borrow().invites.is_empty());
        assert!(hub.feed(1).borrow().party.is_none());
    }
}
