//! The admin routes that return what a deployment knew and what its agent
//! logged: its variables, its secrets, the PC's facts, and the agent's final
//! log. Only the secrets route shows the value of a secret variable.

use anyhow::Context;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use deployarr_core::agent_api::Facts;
use deployarr_core::store::{Source, Value, Vars};
use deployarr_core::variable::VarName;
use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use super::{AppState, internal, json, known_deployment};

/// The routes, under [`ADMIN_API`](super::ADMIN_API).
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/deployments/{id}/variables", get(get_variables))
        .route("/deployments/{id}/secrets", get(get_secrets))
        .route("/deployments/{id}/facts", get(get_facts))
        .route("/deployments/{id}/log", get(get_log))
}

/// A variable in the answer. A secret one is written with no `value`.
#[derive(Serialize)]
struct Variable<'a> {
    name: &'a VarName,
    secret: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    source: &'a Source,
}

/// Each variable, in name order. A template can copy a secret into a plain
/// variable, so the value of a plain one has each secret masked.
fn shown(vars: &Vars) -> Vec<Variable<'_>> {
    let redactor = vars.redactor();
    let redact = |text: &String| redactor.redact(text).into_owned();
    vars.iter()
        .map(|var| Variable {
            name: var.name(),
            secret: var.is_secret(),
            value: (!var.is_secret()).then(|| match var.value() {
                Value::Scalar(text) => Value::Scalar(redact(text)),
                Value::List(items) => Value::List(items.iter().map(redact).collect()),
            }),
            source: var.source(),
        })
        .collect()
}

/// `GET /deployments/{id}/variables`: the variables that the server stored
/// when it created the deployment, each as `{"name", "secret", "value",
/// "source"}`. A secret one has no `value`. 404 when the server holds no such
/// deployment.
async fn get_variables(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match variables(&state.pool, id).await {
        Ok(vars) => json(StatusCode::OK, &shown(&vars)),
        Err(error) => internal(&error),
    }
}

/// A secret in the answer of [`get_secrets`].
#[derive(Serialize)]
struct Secret<'a> {
    name: &'a VarName,
    value: &'a Value,
    source: &'a Source,
}

/// `GET /deployments/{id}/secrets`: each secret variable that the server
/// stored when it created the deployment, as `{"name", "value", "source"}`,
/// in name order. A browser does not cache the answer. 404 when the server
/// holds no such deployment.
async fn get_secrets(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match variables(&state.pool, id).await {
        Ok(vars) => {
            let secrets: Vec<Secret<'_>> = vars
                .iter()
                .filter(|var| var.is_secret())
                .map(|var| Secret {
                    name: var.name(),
                    value: var.value(),
                    source: var.source(),
                })
                .collect();
            (
                [(header::CACHE_CONTROL, "no-store")],
                json(StatusCode::OK, &secrets),
            )
                .into_response()
        }
        Err(error) => internal(&error),
    }
}

async fn variables(pool: &SqlitePool, id: Uuid) -> anyhow::Result<Vars> {
    let stored: String = sqlx::query_scalar("SELECT variables FROM deployments WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(pool)
        .await
        .context("read a deployment's variables")?;
    serde_json::from_str(&stored).with_context(|| format!("the stored variables of {id}"))
}

/// The answer of [`get_facts`].
#[derive(Serialize)]
struct FactsAnswer {
    /// `None` when the registration held no facts. It is written as `null`.
    facts: Option<Facts>,
}

/// `GET /deployments/{id}/facts`: `{"facts": {...}}` with the [`Facts`] of
/// the registration that created the deployment, each unknown one as `null`.
/// `{"facts": null}` when that registration held none. 404 when the server
/// holds no such deployment.
async fn get_facts(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match facts(&state.pool, id).await {
        Ok(facts) => json(StatusCode::OK, &FactsAnswer { facts }),
        Err(error) => internal(&error),
    }
}

async fn facts(pool: &SqlitePool, id: Uuid) -> anyhow::Result<Option<Facts>> {
    let stored: Option<String> = sqlx::query_scalar("SELECT facts FROM deployments WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(pool)
        .await
        .context("read a deployment's facts")?;
    stored
        .map(|facts| serde_json::from_str(&facts))
        .transpose()
        .with_context(|| format!("the stored facts of {id}"))
}

/// `GET /deployments/{id}/log`: the final CMTrace log, as the bytes that the
/// agent uploaded. 404 when the agent has sent none, or when the server holds
/// no such deployment.
async fn get_log(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match log(&state.pool, id).await {
        Ok(Some(log)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            log,
        )
            .into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            "the deployment's agent has sent no log",
        )
            .into_response(),
        Err(error) => internal(&error),
    }
}

async fn log(pool: &SqlitePool, id: Uuid) -> anyhow::Result<Option<Vec<u8>>> {
    sqlx::query_scalar("SELECT log FROM deployment_logs WHERE deployment_id = ?")
        .bind(id.to_string())
        .fetch_optional(pool)
        .await
        .context("read a deployment's log")
}
