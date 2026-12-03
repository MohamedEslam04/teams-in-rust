//! "Make a test call" (Settings > Devices): a call with Teams' echo bot, which plays a prompt,
//! records you and plays it back, then hangs up. The call itself is an outgoing call of
//! `call_direct` (ringing screen, then the call window) placed with
//! `NgcClient::place_test_call`; the bot is added once it runs, with the 1:1 chat with it found or
//! created here, and the call ends when the bot leaves (`calling::signaling::echo`). UNVERIFIED
//! live in IronTeams (rusty-teams, MIT, runs it live).

use anyhow::Context;
use calling::signaling::echo::{echo_bot_threads, echo_chat_body};
use reqwest::Method;
use teams_proto::Client;

/// What the ringing screen and the call window call the test call.
pub(crate) const TEST_CALL_NAME: &str = "Test call";
/// The banner when the echo bot could not be added: the call is hung up.
pub(crate) const TEST_CALL_FAILED: &str =
    "The test call couldn't reach Teams' echo service. Try again later.";

/// The 1:1 chat of `me` with the echo bot, which the bot's add names: found under either of its
/// ids, else created (a unique-roster chat, so creating it again finds the same one).
pub(super) async fn echo_thread(client: &Client, me: &str) -> anyhow::Result<String> {
    let ids = echo_bot_threads(me).context("a test call needs a work or school account")?;
    let base = client.chat_service().await;
    for id in &ids {
        if exists(client, &base, id).await {
            tracing::info!("test call: the chat with the echo bot exists");
            return Ok(id.clone());
        }
    }
    let url = format!("{base}/v1/threads");
    let (status, _, location) = client
        .request_location(Method::POST, &url, Some(&echo_chat_body(me)), &[])
        .await?;
    tracing::info!(status, "test call: the chat with the echo bot created");
    if let Some(id) = location
        .as_deref()
        .and_then(teams_proto::threads::thread_id_from_location)
    {
        return Ok(id);
    }
    // Created without an id in the answer: the unique roster's chat is found under its id.
    for id in &ids {
        if exists(client, &base, id).await {
            return Ok(id.clone());
        }
    }
    anyhow::bail!("the chat with the echo bot couldn't be created (HTTP {status})")
}

/// Whether the chat `id` is there for us.
async fn exists(client: &Client, base: &str, id: &str) -> bool {
    let url = format!(
        "{base}/v1/users/ME/conversations/{}?view=msnp24Equivalent",
        teams_proto::chatsvc::encode_conversation(id)
    );
    matches!(
        client.request(Method::GET, &url, None, &[]).await,
        Ok((status, _)) if (200..300).contains(&status)
    )
}
