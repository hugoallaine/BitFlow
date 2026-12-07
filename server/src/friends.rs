//! Liste d'amis : demande, acceptation, retrait. « Regarder ensemble » n'invite que des amis.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use bitflow_shared::{Friends, UserName};
use sqlx::SqlitePool;

use crate::{App, R, auth::User, err};

pub fn routes() -> Router<App> {
    Router::new().route("/friends", get(list)).route("/friends/{id}", post(add).delete(remove))
}

/// `a` et `b` sont-ils amis (demande acceptée, dans un sens ou l'autre) ?
pub async fn are_friends(db: &SqlitePool, a: i64, b: i64) -> R<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM friends WHERE accepted = 1 AND ((requester = ?1 AND target = ?2) OR (requester = ?2 AND target = ?1)))",
    )
    .bind(a)
    .bind(b)
    .fetch_one(db)
    .await?)
}

async fn list(State(app): State<App>, u: User) -> R<Json<Friends>> {
    let q = |sql: &'static str| sqlx::query_as::<_, UserName>(sql).bind(u.id).fetch_all(&app.db);
    Ok(Json(Friends {
        friends: q("SELECT u.id, u.name FROM friends f JOIN users u ON u.id = CASE WHEN f.requester = ?1 THEN f.target ELSE f.requester END
                    WHERE f.accepted = 1 AND ?1 IN (f.requester, f.target) ORDER BY u.name COLLATE NOCASE")
        .await?,
        incoming: q("SELECT u.id, u.name FROM friends f JOIN users u ON u.id = f.requester WHERE f.target = ? AND f.accepted = 0 ORDER BY u.name COLLATE NOCASE").await?,
        outgoing: q("SELECT u.id, u.name FROM friends f JOIN users u ON u.id = f.target WHERE f.requester = ? AND f.accepted = 0 ORDER BY u.name COLLATE NOCASE").await?,
    }))
}

/// Accepte la demande reçue de `id`, sinon lui envoie une demande.
async fn add(State(app): State<App>, u: User, Path(id): Path<i64>) -> R<StatusCode> {
    if id == u.id || sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE id = ?").bind(id).fetch_optional(&app.db).await?.is_none() {
        return err(StatusCode::NOT_FOUND, "compte introuvable");
    }
    let accepted = sqlx::query("UPDATE friends SET accepted = 1 WHERE requester = ? AND target = ?").bind(id).bind(u.id).execute(&app.db).await?;
    if accepted.rows_affected() == 0 {
        sqlx::query("INSERT OR IGNORE INTO friends(requester, target) VALUES (?, ?)").bind(u.id).bind(id).execute(&app.db).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Retire l'ami, refuse ou annule la demande.
async fn remove(State(app): State<App>, u: User, Path(id): Path<i64>) -> R<StatusCode> {
    sqlx::query("DELETE FROM friends WHERE (requester = ?1 AND target = ?2) OR (requester = ?2 AND target = ?1)").bind(u.id).bind(id).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn friendship_needs_acceptance() {
        // Fichier temporaire : « :memory: » donnerait une base par connexion du pool.
        let file = std::env::temp_dir().join(format!("bitflow-friends-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let db = crate::db::open(&file).await.unwrap();
        for (id, name) in [(1, "a"), (2, "b")] {
            sqlx::query("INSERT INTO users(id, name) VALUES (?, ?)").bind(id).bind(name).execute(&db).await.unwrap();
        }
        sqlx::query("INSERT INTO friends(requester, target) VALUES (1, 2)").execute(&db).await.unwrap();
        assert!(!are_friends(&db, 1, 2).await.ok().unwrap());
        sqlx::query("UPDATE friends SET accepted = 1 WHERE requester = 1 AND target = 2").execute(&db).await.unwrap();
        assert!(are_friends(&db, 2, 1).await.ok().unwrap());
        assert!(sqlx::query("INSERT INTO friends(requester, target) VALUES (1, 1)").execute(&db).await.is_err());
    }
}
