//! Lab spine links (docs/ROADMAP.md → 73.15, docs/design/LAB_BASE.md §2).
//!
//! A link joins any two owned objects (`run`, `account`, `trade`, `session`)
//! for one user. Unique on (user, from, to, kind), written by the code that
//! creates the second object inside its transaction, never reconstructed from
//! timestamps. Owner/engine writes are allowed; an agent may write only a link
//! touching its own session id. Reads are per user and, for a token, filtered
//! to the accounts/trades it may see.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{SqliteConnection, SqlitePool};

use crate::{
    auth::{ApiError, AuthInfo},
    AppState,
};

pub const OBJECT_KINDS: [&str; 4] = ["run", "account", "trade", "session"];

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub from_kind: String,
    pub from_id: String,
    pub to_kind: String,
    pub to_id: String,
    pub kind: String,
    pub created_by: String,
    pub created_at: i64,
}

pub fn valid_kind(kind: &str) -> bool {
    OBJECT_KINDS.contains(&kind)
}

/// Insert one link; returns whether a new row was created. `ON CONFLICT DO
/// NOTHING` makes a repeated engine write harmless.
#[allow(clippy::too_many_arguments)]
pub async fn insert_on(
    conn: &mut SqliteConnection,
    user_id: i64,
    from_kind: &str,
    from_id: &str,
    to_kind: &str,
    to_id: &str,
    kind: &str,
    created_by: &str,
) -> Result<bool, sqlx::Error> {
    for (label, value) in [("from_kind", from_kind), ("to_kind", to_kind)] {
        if !valid_kind(value) {
            return Err(sqlx::Error::Protocol(format!(
                "invalid link {label} {value:?}"
            )));
        }
    }
    if from_id.trim().is_empty()
        || to_id.trim().is_empty()
        || kind.trim().is_empty()
        || created_by.trim().is_empty()
    {
        return Err(sqlx::Error::Protocol(
            "link ids, kind and created_by must be non-empty".to_owned(),
        ));
    }
    let actor_ok = created_by == "owner"
        || created_by == "engine"
        || created_by
            .strip_prefix("agent:")
            .is_some_and(|id| !id.trim().is_empty());
    if !actor_ok {
        return Err(sqlx::Error::Protocol(format!(
            "invalid link created_by {created_by:?}"
        )));
    }
    if let Some(agent_id) = created_by.strip_prefix("agent:") {
        let own_session = (from_kind == "session" && from_id == agent_id)
            || (to_kind == "session" && to_id == agent_id);
        if !own_session {
            return Err(sqlx::Error::Protocol(
                "an agent may link only its own session".to_owned(),
            ));
        }
        let other = if from_kind == "session" && from_id == agent_id {
            (to_kind, to_id)
        } else {
            (from_kind, from_id)
        };
        if !agent_owns_object(conn, user_id, other.0, other.1).await? {
            return Err(sqlx::Error::Protocol(
                "an agent may link its session only to an object it owns".to_owned(),
            ));
        }
    }
    let result = sqlx::query(
        "INSERT INTO links (user_id, from_kind, from_id, to_kind, to_id, kind, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(user_id, from_kind, from_id, to_kind, to_id, kind) DO NOTHING",
    )
    .bind(user_id)
    .bind(from_kind)
    .bind(from_id)
    .bind(to_kind)
    .bind(to_id)
    .bind(kind)
    .bind(created_by)
    .bind(crate::now_seconds())
    .execute(&mut *conn)
    .await?;
    Ok(result.rows_affected() > 0)
}

async fn agent_owns_object(
    conn: &mut SqliteConnection,
    user_id: i64,
    kind: &str,
    id: &str,
) -> Result<bool, sqlx::Error> {
    let count: i64 = match kind {
        "account" => {
            sqlx::query_scalar("SELECT COUNT(*) FROM accounts WHERE id = ? AND user_id = ?")
                .bind(id)
                .bind(user_id)
                .fetch_one(&mut *conn)
                .await?
        }
        "trade" => {
            sqlx::query_scalar("SELECT COUNT(*) FROM trades WHERE id = ? AND user_id = ?")
                .bind(id)
                .bind(user_id)
                .fetch_one(&mut *conn)
                .await?
        }
        "run" => i64::from(
            crate::experiments::Store::from_env()
                .get(user_id, id)
                .is_some(),
        ),
        "session" => i64::from(id == "session"),
        _ => 0,
    };
    Ok(count > 0)
}

/// One-time startup backfill for pre-73.15 backtest trades: each trade with a
/// `run_id` gets its run→trade link. Idempotent and logs only the new count.
pub async fn backfill_run_trades(pool: &SqlitePool, owner_id: i64) -> Result<usize, sqlx::Error> {
    let rows: Vec<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, run_id, user_id FROM trades \
         WHERE source = 'backtest' AND run_id IS NOT NULL ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let mut tx = pool.begin().await?;
    let mut inserted = 0usize;
    for (trade_id, run_id, user_id) in rows {
        if insert_on(
            &mut tx,
            user_id.unwrap_or(owner_id),
            "run",
            &run_id,
            "trade",
            &trade_id,
            "trade",
            "engine",
        )
        .await?
        {
            inserted += 1;
        }
    }
    tx.commit().await?;
    if inserted > 0 {
        tracing::info!(count = inserted, "backfilled links for legacy run trades");
    }
    Ok(inserted)
}

#[derive(Clone, Debug)]
pub struct ObjectRef {
    pub kind: String,
    pub id: String,
}

impl ObjectRef {
    pub fn parse(value: &str) -> Result<Self, ApiError> {
        let value = value.trim();
        let (kind, id) = value.split_once(':').ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "link object must be `<kind>:<id>`",
            )
        })?;
        if !valid_kind(kind) || id.trim().is_empty() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("invalid link object {value:?}"),
            ));
        }
        Ok(Self {
            kind: kind.to_owned(),
            id: id.to_owned(),
        })
    }
}

pub async fn list_for(
    pool: &SqlitePool,
    user_id: i64,
    from: Option<&ObjectRef>,
    to: Option<&ObjectRef>,
) -> Result<Vec<LinkView>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT from_kind, from_id, to_kind, to_id, kind, created_by, created_at \
         FROM links WHERE user_id = ?",
    );
    let mut binds: Vec<&str> = vec![];
    if let Some(from) = from {
        sql.push_str(" AND from_kind = ? AND from_id = ?");
        binds.push(&from.kind);
        binds.push(&from.id);
    }
    if let Some(to) = to {
        sql.push_str(" AND to_kind = ? AND to_id = ?");
        binds.push(&to.kind);
        binds.push(&to.id);
    }
    sql.push_str(" ORDER BY created_at, kind, from_kind, from_id, to_kind, to_id");
    let mut query =
        sqlx::query_as::<_, (String, String, String, String, String, String, i64)>(&sql)
            .bind(user_id);
    for bind in binds {
        query = query.bind(bind);
    }
    Ok(query
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(
            |(from_kind, from_id, to_kind, to_id, kind, created_by, created_at)| LinkView {
                from_kind,
                from_id,
                to_kind,
                to_id,
                kind,
                created_by,
                created_at,
            },
        )
        .collect())
}

#[derive(Deserialize)]
pub struct LinksQuery {
    pub from: Option<String>,
    pub to: Option<String>,
}

fn refs(query: &LinksQuery) -> Result<(Option<ObjectRef>, Option<ObjectRef>), ApiError> {
    if query.from.is_none() && query.to.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "pass `from=<kind>:<id>` or `to=<kind>:<id>`",
        ));
    }
    let from = query.from.as_deref().map(ObjectRef::parse).transpose()?;
    let to = query.to.as_deref().map(ObjectRef::parse).transpose()?;
    Ok((from, to))
}

/// `GET /api/links?from=<kind>:<id>` or `?to=<kind>:<id>`.
pub async fn list_links(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Query(query): Query<LinksQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth).await?;
    let (from, to) = refs(&query)?;
    let links = if let Some(token_id) = auth.and_then(AuthInfo::token_id) {
        match crate::api_tokens::by_id(&state, token_id).await? {
            Some(token) => {
                list_visible(&state, &token, user_id, from.as_ref(), to.as_ref()).await?
            }
            None => Vec::new(),
        }
    } else {
        list_for(&state.pool, user_id, from.as_ref(), to.as_ref())
            .await
            .map_err(ApiError::internal)?
    };
    Ok(Json(json!({ "links": links })))
}

async fn object_visible(
    state: &AppState,
    token: &crate::api_tokens::TokenRow,
    visible: &crate::agents::Visible,
    user_id: i64,
    kind: &str,
    id: &str,
) -> Result<bool, ApiError> {
    match kind {
        "account" => crate::agents::account_visible(state, token, id).await,
        "trade" => {
            let row: Option<(Option<String>, Option<i64>)> =
                sqlx::query_as("SELECT account_id, user_id FROM trades WHERE id = ?")
                    .bind(id)
                    .fetch_optional(state.reader())
                    .await
                    .map_err(ApiError::internal)?;
            let owner = crate::users::resolve_owner_id(&state.pool).await;
            Ok(match row {
                Some((Some(account), trade_user))
                    if trade_user.or(owner) == token.user_id.or(owner) =>
                {
                    crate::agents::account_visible(state, token, &account).await?
                }
                Some((None, trade_user))
                    if trade_user.or(owner) == token.user_id.or(owner)
                        && token.allowed_accounts.is_empty() =>
                {
                    visible.unassigned && user_id == token.user_id.unwrap_or(owner.unwrap_or(0))
                }
                _ => false,
            })
        }
        "session" => Ok(id == token.id || token.allowed_accounts.is_empty()),
        _ => Ok(true),
    }
}

async fn list_visible(
    state: &AppState,
    token: &crate::api_tokens::TokenRow,
    user_id: i64,
    from: Option<&ObjectRef>,
    to: Option<&ObjectRef>,
) -> Result<Vec<LinkView>, ApiError> {
    let visible = crate::agents::visible_accounts(state, token).await?;
    let links = list_for(&state.pool, user_id, from, to)
        .await
        .map_err(ApiError::internal)?;
    let mut kept = Vec::new();
    for link in links {
        if !object_visible(
            state,
            token,
            &visible,
            user_id,
            &link.from_kind,
            &link.from_id,
        )
        .await?
            || !object_visible(state, token, &visible, user_id, &link.to_kind, &link.to_id).await?
        {
            continue;
        }
        kept.push(link);
    }
    Ok(kept)
}

/// MCP `links_get`: same query, restricted to the token's user and to the
/// objects its visible accounts cover.
pub(crate) async fn mcp_get(
    state: &AppState,
    token: &crate::api_tokens::TokenRow,
    args: &Value,
) -> Result<Value, ApiError> {
    let query = LinksQuery {
        from: args.get("from").and_then(Value::as_str).map(str::to_owned),
        to: args.get("to").and_then(Value::as_str).map(str::to_owned),
    };
    let (from, to) = refs(&query)?;
    let Some(user_id) = token.user_id else {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "this token has no owner and cannot read links",
        ));
    };
    let kept = list_visible(state, token, user_id, from.as_ref(), to.as_ref()).await?;
    Ok(json!({ "links": kept }))
}
