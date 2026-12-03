//! Calls to the Teams app service. The web client sends these to `regionGtms.appService` or,
//! behind a flag, to `regionGtms.middleTier`; both answer the same `beta/…/apps/…` paths
//! (verified live 2026-11-19), so IronTeams uses the middle tier it already knows. Both hosts are
//! on `teams.microsoft.com`, which gets the Spaces bearer and the skypetoken from the client.

use reqwest::Method;
use serde_json::Value;
use teams_proto::{Client, Error, Result};

use crate::install::Request;

/// The `x-ms-client-caller` header the app service expects on every request.
pub const CALLER: &str = "ironteams";

/// The app service base URL for this user (the middle tier, without a trailing slash).
pub async fn base(client: &Client) -> String {
    client.middle_tier().await.trim_end_matches('/').to_owned()
}

/// Sends a change to the app service (install, uninstall, update, pin). The request's URL must
/// be on the app service host the client already uses; the answer is returned as JSON (`Null`
/// when empty), any other status than 2xx is an error.
pub async fn send(client: &Client, context: &'static str, req: &Request) -> Result<Value> {
    // The URL names apps and teams and can carry a query: the line has the call and the status.
    let started = std::time::Instant::now();
    let (status, text) = match client
        .request(
            req.method.clone(),
            &req.url,
            req.body.as_ref(),
            &[("x-ms-client-caller", CALLER)],
        )
        .await
    {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(
                context,
                method = %req.method,
                err = %err_kind(&e),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "apps: change not sent"
            );
            return Err(e);
        }
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    if !(200..300).contains(&status) {
        tracing::warn!(context, method = %req.method, status, elapsed_ms, "apps: change refused");
        return Err(Error::status(context, status, &text));
    }
    tracing::info!(context, method = %req.method, status, elapsed_ms, "apps: change done");
    if text.trim().is_empty() {
        Ok(Value::Null)
    } else {
        Ok(serde_json::from_str(&text)?)
    }
}

/// What failed, for a log line: the error kind, never its message.
pub(crate) fn err_kind(e: &Error) -> &'static str {
    match e {
        Error::Status { .. } => "status",
        Error::Http(_) => "http",
        Error::Protocol(_) => "protocol",
        _ => "other",
    }
}

/// Sends a read to the app service and parses the JSON answer. Some reads are POSTs (search,
/// the Store home, batched definitions, the aggregated entitlements); none of them changes
/// anything.
pub(crate) async fn read(
    client: &Client,
    context: &'static str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    let url = format!("{}/{path}", base(client).await);
    let (status, text) = client
        .request(method, &url, body, &[("x-ms-client-caller", CALLER)])
        .await?;
    if !(200..300).contains(&status) {
        return Err(Error::status(context, status, &text));
    }
    if text.trim().is_empty() {
        Ok(Value::Null)
    } else {
        Ok(serde_json::from_str(&text)?)
    }
}
