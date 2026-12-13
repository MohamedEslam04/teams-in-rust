//! What the sign-in screen says when sign-in fails. A refusal by the organization's policy gets a
//! plain message and a report the user can copy; a refused device code also makes "Sign in with
//! the browser" the main button. A personal Microsoft account refused by the work sign-in gets a
//! plain message and "Sign in with a Teams (free) account" as the main button. Anything else keeps
//! the generic text.

use crate::fresh_sign_in::{Failed, Method};
use teams_proto::Error;

/// The text for the error screen.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    /// Which plain sentence the screen says (translated in `ui/pages/login.slint`): `personal`,
    /// `blocked-device`, `blocked-browser`, `no-browser`, `closed`, `keyring` (the saved sign-in
    /// cannot be read: the system's password store is locked, missing or not running), or `""`
    /// for any other failure.
    pub kind: &'static str,
    /// The technical text, shown only under "Show details".
    pub message: String,
    /// What the "Copy error details" button copies: the AADSTS code, Microsoft's name for it and
    /// a short description. Empty when the failure is not a policy block. It holds no tenant,
    /// user or trace id, so it is safe to paste into a report. IronTeams sends crash reports unless
    /// you turn them off, and problem reports only when turned on; neither holds such text, so
    /// this is how a block gets reported.
    pub report: String,
    /// "Sign in with the browser" is the main button: a policy refused the device code.
    pub browser_first: bool,
    /// The work sign-in refused a personal Microsoft account (AADSTS500200): "Sign in with a
    /// Teams (free) account" is the main button.
    pub personal_account: bool,
}

/// Microsoft's refusal of a personal account at the work (organizations) sign-in: AADSTS500200
/// ("User account ... is a personal Microsoft account. Personal Microsoft accounts are not
/// supported for this application unless explicitly invited to an organization"), or AADSTS50020
/// for the identity provider live.com.
fn is_personal_account_refusal(text: &str) -> bool {
    text.contains("AADSTS500200")
        || text.contains("is a personal Microsoft account")
        || (text.contains("AADSTS50020") && text.contains("live.com"))
}

/// The message and report for a failed sign-in. The method comes from [`Failed`]; an error
/// without it is the device code's (a stored session refused at start).
pub fn describe(err: &anyhow::Error) -> Shown {
    let (method, cause) = match err.downcast_ref::<Failed>() {
        Some(f) => (f.method, &f.err),
        None => (Method::DeviceCode, err),
    };
    if is_personal_account_refusal(&cause.to_string()) {
        return Shown {
            kind: "personal",
            message: "This is a personal Microsoft account. Sign in to Teams (free) instead."
                .into(),
            report: String::new(),
            browser_first: false,
            personal_account: true,
        };
    }
    if let Some(Error::PolicyBlocked {
        code,
        name,
        summary,
        ..
    }) = cause.downcast_ref::<Error>()
    {
        return match method {
            Method::DeviceCode => Shown {
                kind: "blocked-device",
                message: "Your organization blocks signing in with a device code (a Conditional \
                          Access policy or a security setting). Sign in with the browser instead. \
                          If that is refused too, ask your IT administrator, and copy the details \
                          below for them."
                    .into(),
                report: format!("IronTeams sign-in blocked: AADSTS{code} ({name}). {summary}"),
                browser_first: true,
                personal_account: false,
            },
            Method::Browser => Shown {
                kind: "blocked-browser",
                message: "Your organization blocks this sign-in, in the browser too. A policy of \
                          your organization (Conditional Access or a security setting) refuses \
                          it. Ask your IT administrator, and copy the details below for them."
                    .into(),
                report: format!(
                    "IronTeams browser sign-in blocked: AADSTS{code} ({name}). {summary}"
                ),
                browser_first: false,
                personal_account: false,
            },
        };
    }
    let plain = |kind: &'static str, message: &str| Shown {
        kind,
        message: message.into(),
        report: String::new(),
        browser_first: false,
        personal_account: false,
    };
    match cause.downcast_ref::<webhost::Error>() {
        Some(webhost::Error::NoBrowser) => plain(
            "no-browser",
            "Signing in with the browser needs Chrome, Edge or another Chromium browser, and \
             none was found on this computer.",
        ),
        Some(webhost::Error::Closed) => plain(
            "closed",
            "The sign-in window was closed before signing in finished.",
        ),
        _ => match cause.downcast_ref::<session::Error>() {
            Some(session::Error::Keyring(e)) => plain(
                "keyring",
                &format!("The saved sign-in could not be read from the system keyring: {e}"),
            ),
            _ => plain("", &format!("Sign-in failed: {err}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked() -> anyhow::Error {
        teams_proto::auth::parse_device_code(
            r#"{"error":"invalid_request","error_description":"AADSTS53003: Access has been blocked by Conditional Access policies.\r\nTrace ID: 11111111-2222-3333-4444-555555555555\r\nCorrelation ID: 66666666-7777-8888-9999-000000000000","error_codes":[53003]}"#,
        )
        .unwrap_err()
        .into()
    }

    fn by(method: Method, err: impl Into<anyhow::Error>) -> anyhow::Error {
        Failed {
            method,
            err: err.into(),
        }
        .into()
    }

    #[test]
    fn a_refused_device_code_offers_the_browser_and_a_report() {
        for e in [blocked(), by(Method::DeviceCode, blocked())] {
            let s = describe(&e);
            assert!(
                s.message
                    .starts_with("Your organization blocks signing in with a device code"),
                "{}",
                s.message
            );
            assert!(s.message.contains("Sign in with the browser instead"));
            assert!(s.browser_first);
            assert_eq!(s.kind, "blocked-device");
            assert_eq!(
                s.report,
                "IronTeams sign-in blocked: AADSTS53003 (BlockedByConditionalAccess). Access has been blocked by Conditional Access policies."
            );
            // No trace or correlation id, tenant or user in what the user pastes.
            assert!(!s.report.contains("1111"));
            assert!(!s.message.contains("1111"));
        }
    }

    #[test]
    fn a_refused_browser_sign_in_says_so_and_does_not_send_the_user_round() {
        let s = describe(&by(Method::Browser, blocked()));
        assert!(
            s.message
                .starts_with("Your organization blocks this sign-in, in the browser too")
        );
        assert!(!s.browser_first);
        assert_eq!(s.kind, "blocked-browser");
        assert_eq!(
            s.report,
            "IronTeams browser sign-in blocked: AADSTS53003 (BlockedByConditionalAccess). Access has been blocked by Conditional Access policies."
        );
    }

    #[test]
    fn the_browser_window_failures_are_plain() {
        let s = describe(&by(Method::Browser, webhost::Error::NoBrowser));
        assert!(
            s.message
                .starts_with("Signing in with the browser needs Chrome")
        );
        assert!(s.report.is_empty() && !s.browser_first);
        assert_eq!(s.kind, "no-browser");
        let s = describe(&by(Method::Browser, webhost::Error::Closed));
        assert_eq!(s.kind, "closed");
        assert_eq!(
            s.message,
            "The sign-in window was closed before signing in finished."
        );
    }

    #[test]
    fn a_personal_account_at_the_work_sign_in_offers_teams_free() {
        // The text Microsoft returned for a personal account at the organizations authority.
        let body = r#"{"error":"invalid_grant","error_description":"AADSTS500200: User account '{EUII Hidden}' is a personal Microsoft account. Personal Microsoft accounts are not supported for this application unless explicitly invited to an organization. Trace ID: 11111111-2222-3333-4444-555555555555"}"#;
        let e: anyhow::Error = teams_proto::auth::parse_token_response(body)
            .unwrap_err()
            .into();
        for e in [
            by(Method::Browser, anyhow::anyhow!("{e}")),
            by(Method::DeviceCode, anyhow::anyhow!("{e}")),
            e,
        ] {
            let s = describe(&e);
            assert!(s.personal_account);
            assert_eq!(s.kind, "personal");
            assert_eq!(
                s.message,
                "This is a personal Microsoft account. Sign in to Teams (free) instead."
            );
            assert!(s.report.is_empty() && !s.browser_first);
        }
        // The guest wording of the same refusal.
        let guest = anyhow::anyhow!(
            "auth: invalid_grant: AADSTS50020: User account 'x' from identity provider 'live.com' does not exist in tenant"
        );
        assert!(describe(&guest).personal_account);
    }

    #[test]
    fn a_keyring_failure_is_plain_and_not_a_generic_sign_in_failure() {
        let keyring: anyhow::Error = session::Error::keyring_unavailable().into();
        for e in [
            by(Method::Browser, session::Error::keyring_unavailable()),
            keyring,
        ] {
            let s = describe(&e);
            assert_eq!(s.kind, "keyring", "{}", s.message);
            assert!(s.message.starts_with("The saved sign-in could not be read"));
            assert!(s.report.is_empty() && !s.browser_first && !s.personal_account);
        }
        // Other session errors stay generic.
        let other: anyhow::Error = session::Error::NoHome.into();
        assert_eq!(describe(&other).kind, "");
    }

    #[test]
    fn other_failures_keep_the_generic_message_and_have_no_report() {
        let e: anyhow::Error = teams_proto::auth::parse_token_response(
            r#"{"error":"invalid_grant","error_description":"AADSTS70018: wrong user code"}"#,
        )
        .unwrap_err()
        .into();
        let wrapped = by(Method::DeviceCode, anyhow::anyhow!("{e}"));
        for e in [wrapped, e] {
            let s = describe(&e);
            assert_eq!(
                s.message,
                "Sign-in failed: auth: invalid_grant: AADSTS70018: wrong user code"
            );
            assert!(s.report.is_empty());
            assert_eq!(s.kind, "");
            assert!(!s.browser_first && !s.personal_account);
        }
        assert!(!describe(&blocked()).personal_account);
        // A work guest refused by another tenant is not a personal account.
        let other = anyhow::anyhow!("auth: invalid_grant: AADSTS50020: user from tenant contoso");
        assert!(!describe(&other).personal_account);
    }
}
