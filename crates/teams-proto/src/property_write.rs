//! The one way IronTeams writes a JSON-string property of `users/ME/properties` that holds more
//! than the caller's own keys (`simpleCollabUserSettings`, and any later one like it).
//!
//! The property is stored whole, so a write built from an old read would undo what another
//! client changed in between. Every such write therefore goes through [`merge_write`]: read the
//! bag fresh, let the caller merge its change into the stored value (keeping every key it does
//! not know), send the merged value, read the bag back. The caller holds the engine's settings
//! lock around it so two writes of this app never interleave.

use crate::client::Client;
use crate::error::{Error, Result};
use crate::user_settings::{PlannedRequest, property_request};
use serde_json::Value;

/// What the answer to the write was, for the log: the HTTP status, or why there was none.
fn outcome<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok (2xx)".to_owned(),
        Err(Error::Status { status, .. }) => format!("http {status}"),
        Err(e) => format!("failed: {e}"),
    }
}

/// The write of a merged property value. Not sent by this function.
pub fn request(chat_service: &str, name: &str, merged: String) -> PlannedRequest {
    property_request(chat_service, name, Value::String(merged))
}

/// Reads the property bag fresh, builds the value to write with `merge`, writes it and reads the
/// bag back. Logged at INFO with the property name, the operation and the HTTP outcome. Returns
/// the bag as the account has it afterwards; `landed` says whether that bag shows the change, and
/// a bag that does not is logged at WARN (the write was accepted, but the account answers
/// otherwise).
pub async fn merge_write(
    client: &Client,
    name: &'static str,
    operation: &str,
    merge: impl FnOnce(&Value) -> Result<String>,
    landed: impl FnOnce(&Value) -> bool,
) -> Result<Value> {
    let merged = merge(&client.user_properties_fresh().await?)?;
    let planned = request(&client.chat_service().await, name, merged);
    let sent = client.send_planned(&planned).await;
    tracing::info!(
        property = name,
        operation,
        outcome = %outcome(&sent),
        "user property written"
    );
    sent?;
    let after = client.user_properties_fresh().await?;
    if !landed(&after) {
        tracing::warn!(
            property = name,
            operation,
            "user property did not read back as written"
        );
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Method;

    #[test]
    fn the_write_is_a_put_of_the_whole_value_as_a_string() {
        let r = request(
            "https://teams.example/api/chatsvc/emea",
            "p",
            "{\"a\":1}".into(),
        );
        assert_eq!(r.method, Method::PUT);
        assert_eq!(
            r.url,
            "https://teams.example/api/chatsvc/emea/v1/users/ME/properties?name=p"
        );
        assert_eq!(r.body, Some(serde_json::json!({"p": "{\"a\":1}"})));
    }

    #[test]
    fn a_status_error_is_logged_as_its_http_code() {
        let e: Result<()> = Err(Error::status("x", 412, "gone"));
        assert_eq!(outcome(&e), "http 412");
        assert_eq!(outcome(&Ok(())), "ok (2xx)");
    }
}
