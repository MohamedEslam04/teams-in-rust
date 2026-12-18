//! Call history (plans/calls.md K1.1): the user's call log, read from the `48:calllogs` system
//! thread of the chat service. The record type and the parsing are `teams_proto::calllog`
//! (re-exported here); this module pages the log.

use crate::{Error, Result};
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use teams_proto::Client;
use teams_proto::endpoints::Endpoint;

pub use teams_proto::calllog::{
    CallDirection, CallOutcome, CallRecord, Page, call_log_url, parse_page,
};

/// Upper bound on pages followed, so a misbehaving `backwardLink` cannot loop forever.
const MAX_PAGES: usize = 50;

/// Collects up to `limit` records newest first, fetching pages through `fetch` (given a URL,
/// returns that page's JSON) and following `_metadata.backwardLink`. Stops at the limit, when
/// there is no older page, or when a page adds nothing new. A page that fails after the first
/// ends the collection with what was gathered; a failing first page is an error.
pub async fn collect_history<F, Fut>(
    first_url: String,
    limit: usize,
    mut fetch: F,
) -> Result<Vec<CallRecord>>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    let mut records: Vec<CallRecord> = Vec::new();
    let mut seen = HashSet::new();
    let mut url = first_url;
    for page_no in 0..MAX_PAGES {
        let body = match fetch(url).await {
            Ok(body) => body,
            Err(e) if page_no == 0 => return Err(e),
            Err(e) => {
                tracing::warn!("call history: older page failed, keeping what we have: {e}");
                break;
            }
        };
        let page = parse_page(&body);
        let before = records.len();
        records.extend(
            page.records
                .into_iter()
                .filter(|r| seen.insert(r.id.clone())),
        );
        if records.len() >= limit || records.len() == before {
            break;
        }
        match page.older {
            Some(next) => url = next,
            None => break,
        }
    }
    records.sort_by_key(|r| std::cmp::Reverse(r.start_ms));
    records.truncate(limit);
    Ok(records)
}

/// The user's call history, newest first, at most `limit` entries.
pub async fn call_history(client: &Client, limit: usize) -> Result<Vec<CallRecord>> {
    let first = call_log_url(&client.chat_service().await);
    collect_history(first, limit, |url| async move {
        client
            .json(Endpoint::MessageList, reqwest::Method::GET, &url, None)
            .await
            .map_err(Error::from)
    })
    .await
}
