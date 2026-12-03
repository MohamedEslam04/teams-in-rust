//! What the sign-in screen says when sign-in fails. A refusal by the organization's policy gets a
//! plain message and a report the user can copy; a refused device code also makes "Sign in with
//! the browser" the main button. Anything else keeps the generic text.

use crate::fresh_sign_in::{Failed, Method};
use teams_proto::Error;

/// The text for the error screen.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub message: String,
    /// What the "Copy error details" button copies: the AADSTS code, Microsoft's name for it and
    /// a short description. Empty when the failure is not a policy block. It holds no tenant,
    /// user or trace id, so it is safe to paste into a report (the app sends no telemetry, this
    /// is how a block gets reported).
    pub report: String,
    /// "Sign in with the browser" is the main button: a policy refused the device code.
    pub browser_first: bool,
}

/// The message and report for a failed sign-in. The method comes from [`Failed`]; an error
/// without it is the device code's (a stored session refused at start).
pub fn describe(err: &anyhow::Error) -> Shown {
    let (method, cause) = match err.downcast_ref::<Failed>() {
        Some(f) => (f.method, &f.err),
        None => (Method::DeviceCode, err),
    };
    if let Some(Error::PolicyBlocked {
        code,
        name,
        summary,
        ..
    }) = cause.downcast_ref::<Error>()
    {
        return match method {
            Method::DeviceCode => Shown {
                message: "Your organization blocks signing in with a device code (a Conditional \
                          Access policy or a security setting). Sign in with the browser instead. \
                          If that is refused too, ask your IT administrator, and copy the details \
                          below for them."
                    .into(),
                report: format!("IronTeams sign-in blocked: AADSTS{code} ({name}). {summary}"),
                browser_first: true,
            },
            Method::Browser => Shown {
                message: "Your organization blocks this sign-in, in the browser too. A policy of \
                          your organization (Conditional Access or a security setting) refuses \
                          it. Ask your IT administrator, and copy the details below for them."
                    .into(),
                report: format!(
                    "IronTeams browser sign-in blocked: AADSTS{code} ({name}). {summary}"
                ),
                browser_first: false,
            },
        };
    }
    let plain = |message: &str| Shown {
        message: message.into(),
        report: String::new(),
        browser_first: false,
    };
    match cause.downcast_ref::<webhost::Error>() {
        Some(webhost::Error::NoBrowser) => plain(
            "Signing in with the browser needs Chrome, Edge or another Chromium browser, and \
             none was found on this computer.",
        ),
        Some(webhost::Error::Closed) => {
            plain("The sign-in window was closed before signing in finished.")
        }
        _ => plain(&format!("Sign-in failed: {err}")),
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
        let s = describe(&by(Method::Browser, webhost::Error::Closed));
        assert_eq!(
            s.message,
            "The sign-in window was closed before signing in finished."
        );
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
            assert!(!s.browser_first);
        }
    }
}
