//! Profile card: the person details Teams shows when you click a name or avatar.
//!
//! The base is `fetchShortProfile` (name, email). Job title, department and office come from the
//! Delve "Loki" person card, which is best effort: it needs a regional host, answers 400
//! `ClientTypeMissing` without the `X-ClientType` header, and may hold no work details at all.
//! Presence, status note and work location come from [`crate::presence`].

use crate::broker::Audience;
use crate::client::Client;
use crate::client_info::TEAMS_ORIGIN;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::Value;
use std::sync::atomic::Ordering;

/// What the profile card shows about a person.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileCard {
    pub mri: String,
    pub display_name: String,
    pub email: Option<String>,
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub company: Option<String>,
    pub office_location: Option<String>,
}

/// The work details Loki reports for a person.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LokiDetails {
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub company: Option<String>,
    pub office_location: Option<String>,
}

/// Parses a Loki `person` answer (`{person:{…}}` in v2, the bare object in v1). Each field takes
/// the first source that has it. Key names inside `workDetails[].value` are not verified against
/// a populated account.
pub fn parse_loki_person(v: &Value) -> LokiDetails {
    let person = v.get("person").unwrap_or(v);
    let mut out = LokiDetails::default();
    for src in ["workDetails", "enhancedWorkDetails"] {
        let entries: Vec<&Value> = match person.get(src) {
            Some(Value::Array(a)) => a.iter().map(|e| e.get("value").unwrap_or(e)).collect(),
            Some(o @ Value::Object(_)) => vec![o.get("value").unwrap_or(o)],
            _ => vec![],
        };
        for e in entries {
            let pick = |keys: &[&str]| {
                keys.iter().find_map(|k| {
                    e.get(*k)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
            };
            out.job_title = out.job_title.take().or(pick(&["jobTitle", "title"]));
            out.department = out.department.take().or(pick(&["department"]));
            out.company = out.company.take().or(pick(&["companyName", "company"]));
            out.office_location =
                out.office_location
                    .take()
                    .or(pick(&["officeLocation", "office", "location"]));
        }
    }
    out
}

/// Directory details Graph keeps for a person: phones, office, and their manager.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirectoryDetails {
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub company: Option<String>,
    pub office_location: Option<String>,
    pub work_phone: Option<String>,
    pub mobile_phone: Option<String>,
    /// The manager's display name.
    pub manager: Option<String>,
}

/// `GET /v1.0/users/{oid}` with the fields the card shows.
pub fn directory_user_url(oid: &str) -> String {
    crate::graph::graph_url(
        &["users", oid],
        "$select=jobTitle,department,companyName,officeLocation,businessPhones,mobilePhone",
    )
}

/// `GET /v1.0/users/{oid}/manager`.
pub fn directory_manager_url(oid: &str) -> String {
    crate::graph::graph_url(&["users", oid, "manager"], "$select=displayName")
}

/// Parses a Graph `user` (and, when given, its manager).
pub fn parse_directory_user(user: &Value, manager: Option<&Value>) -> DirectoryDetails {
    use crate::graph::str_of;
    DirectoryDetails {
        job_title: str_of(user, "jobTitle"),
        department: str_of(user, "department"),
        company: str_of(user, "companyName"),
        office_location: str_of(user, "officeLocation"),
        work_phone: user["businessPhones"]
            .as_array()
            .and_then(|a| a.iter().filter_map(Value::as_str).find(|s| !s.is_empty()))
            .map(str::to_owned),
        mobile_phone: str_of(user, "mobilePhone"),
        manager: manager.and_then(|m| str_of(m, "displayName")),
    }
}

/// A person in the organization chart: the manager or one direct report.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OrgPerson {
    pub mri: String,
    pub name: String,
    pub job_title: Option<String>,
}

/// A person's place in the organization: who they report to and who reports to them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OrgDetails {
    pub manager: Option<OrgPerson>,
    /// `None` when Graph would not list them (as opposed to an empty list: nobody reports to
    /// this person).
    pub reports: Option<Vec<OrgPerson>>,
}

/// `GET /v1.0/users/{oid}/manager` with the fields the chart shows.
pub fn org_manager_url(oid: &str) -> String {
    crate::graph::graph_url(
        &["users", oid, "manager"],
        "$select=id,displayName,jobTitle",
    )
}

/// `GET /v1.0/users/{oid}/directReports`.
pub fn direct_reports_url(oid: &str) -> String {
    crate::graph::graph_url(
        &["users", oid, "directReports"],
        "$select=id,displayName,jobTitle&$top=100",
    )
}

/// Reads a Graph `user` as a chart person (`None` without an id, or for a non-user object such
/// as a contact).
pub fn parse_org_person(v: &Value) -> Option<OrgPerson> {
    use crate::graph::str_of;
    let id = str_of(v, "id")?;
    let kind = v["@odata.type"].as_str().unwrap_or("#microsoft.graph.user");
    if kind != "#microsoft.graph.user" {
        return None;
    }
    Some(OrgPerson {
        mri: format!("8:orgid:{id}"),
        name: str_of(v, "displayName").unwrap_or_default(),
        job_title: str_of(v, "jobTitle"),
    })
}

/// Reads a Graph `directReports` answer, people only, in the order Graph gives them.
pub fn parse_direct_reports(v: &Value) -> Vec<OrgPerson> {
    crate::graph::values(v)
        .iter()
        .filter_map(parse_org_person)
        .collect()
}

/// Whether the answers of the Delve regions, all tried, say it refuses the account: every one was
/// 403 (a 404 or a 200 anywhere means a person Delve knows or does not, not a refusal). Seen live
/// 2026-12-04 for a guest: 403 in `nam`, `eur` and `apc`, for each person card.
fn delve_refuses(statuses: &[u16]) -> bool {
    !statuses.is_empty() && statuses.iter().all(|s| *s == 403)
}

/// Loki host prefixes to try for a chat-service URL, the user's own region first.
pub fn loki_prefixes(chat_service: &str) -> Vec<&'static str> {
    let host = url::Url::parse(chat_service)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    let own = match host.split('.').next().unwrap_or_default() {
        "amer" | "us" | "na" => Some("nam"),
        "emea" | "eu" | "uk" | "de" | "fr" => Some("eur"),
        "apac" | "in" | "au" | "jp" => Some("apc"),
        _ => None,
    };
    let mut out: Vec<&'static str> = own.into_iter().collect();
    for p in ["nam", "eur", "apc"] {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

impl Client {
    /// `GET /users/{oid}/manager`. A person without a manager answers 404: that is remembered per
    /// person for the run and not asked again, and a lookup made while another of the same person
    /// is out waits for it (seen live 2026-12-04: five requests, five 404, for one person).
    async fn manager_json(&self, oid: &str, context: &'static str, url: &str) -> Result<Value> {
        let slot = self
            .no_manager
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(oid.to_owned())
            .or_default()
            .clone();
        let mut none = slot.lock().await;
        if *none {
            return Err(Error::status(context, 404, "no manager (remembered)"));
        }
        let answer = self
            .json_as(
                Endpoint::Graph(context),
                &Audience::Graph,
                Method::GET,
                url,
                None,
            )
            .await;
        if matches!(&answer, Err(Error::Status { status: 404, .. })) {
            *none = true;
        }
        answer
    }

    /// A person's directory entry and their manager, read from Graph (read only; UNVERIFIED live,
    /// see docs/protocol.md). A person without a manager (or one Graph will not show) has none.
    pub async fn directory_details(&self, mri: &str) -> Result<DirectoryDetails> {
        let oid = crate::people::oid_of_mri(mri)
            .ok_or_else(|| Error::Protocol("not a directory person".into()))?;
        let (user_url, manager_url) = (directory_user_url(oid), directory_manager_url(oid));
        let (user, manager) = tokio::join!(
            self.json_as(
                Endpoint::Graph("directory user"),
                &Audience::Graph,
                Method::GET,
                &user_url,
                None
            ),
            self.manager_json(oid, "directory manager", &manager_url),
        );
        Ok(parse_directory_user(&user?, manager.ok().as_ref()))
    }

    /// A person's manager and direct reports from Graph (read only; UNVERIFIED live, like
    /// [`Client::directory_details`]). A person without a manager has none; if the reports cannot
    /// be listed `reports` is `None`.
    pub async fn org_details(&self, mri: &str) -> Result<OrgDetails> {
        let oid = crate::people::oid_of_mri(mri)
            .ok_or_else(|| Error::Protocol("not a directory person".into()))?;
        let (manager_url, reports_url) = (org_manager_url(oid), direct_reports_url(oid));
        let (manager, reports) = tokio::join!(
            self.manager_json(oid, "org manager", &manager_url),
            self.json_as(
                Endpoint::Graph("direct reports"),
                &Audience::Graph,
                Method::GET,
                &reports_url,
                None
            ),
        );
        if let (Err(_), Err(e)) = (&manager, &reports) {
            return Err(Error::Protocol(format!("org details: {e}")));
        }
        Ok(OrgDetails {
            manager: manager.ok().as_ref().and_then(parse_org_person),
            reports: reports.ok().as_ref().map(parse_direct_reports),
        })
    }

    /// Name, email and (when Delve has them) job title, department and office of one person.
    pub async fn profile_card(&self, mri: &str) -> Result<ProfileCard> {
        let p = self
            .profiles(&[mri.to_string()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Protocol("no profile for that person".into()))?;
        let loki = match p.email.as_deref() {
            Some(email) => self.loki_details(email).await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "no Delve details");
                LokiDetails::default()
            }),
            None => LokiDetails::default(),
        };
        Ok(ProfileCard {
            mri: p.mri,
            display_name: p.display_name,
            email: p.email,
            job_title: p.job_title.or(loki.job_title),
            department: p.department.or(loki.department),
            company: loki.company,
            office_location: loki.office_location,
        })
    }

    /// Work details from the Delve person card for an email address.
    pub async fn loki_details(&self, email: &str) -> Result<LokiDetails> {
        // Every region answered 403 earlier: Delve refuses this account, and asking is no use.
        if self.loki_refused.load(Ordering::Relaxed) {
            return Err(Error::status("delve person", 403, "refused earlier"));
        }
        // Until Delve's answer to this account is known one card asks and the others wait for it,
        // so a burst of cards sends one probe (3 regions at most), not one each.
        let _probe = if self.loki_settled.load(Ordering::Relaxed) {
            None
        } else {
            let probe = self.loki_probe.lock().await;
            if self.loki_settled.load(Ordering::Relaxed) {
                None
            } else {
                Some(probe)
            }
        };
        if self.loki_refused.load(Ordering::Relaxed) {
            return Err(Error::status("delve person", 403, "refused earlier"));
        }
        let enc = url::form_urlencoded::byte_serialize(email.as_bytes()).collect::<String>();
        let mut last = Error::Protocol("no Delve host answered".into());
        let mut statuses = Vec::new();
        for prefix in loki_prefixes(&self.chat_service().await) {
            let url = format!(
                "https://{prefix}.loki.delve.office.com/api/v2/person?smtp={enc}&personaType=User&locale=en-gb"
            );
            let (status, text) = self
                .request_as(
                    &Audience::Loki,
                    Method::GET,
                    &url,
                    None,
                    &[
                        ("X-ClientType", "MicrosoftTeams"),
                        ("X-ClientScenario", "TeamsProfileCard"),
                        ("Origin", TEAMS_ORIGIN),
                    ],
                )
                .await?;
            statuses.push(status);
            // Anything but a 403 is Delve answering this account: no refusal to wait for.
            if status != 403 {
                self.loki_settled.store(true, Ordering::Relaxed);
            }
            match status {
                200..=299 => return Ok(parse_loki_person(&serde_json::from_str(&text)?)),
                // Wrong region: the service answers 403 or 404 on the others.
                403 | 404 => last = Error::status("delve person", status, &text),
                _ => return Err(Error::status("delve person", status, &text)),
            }
        }
        if delve_refuses(&statuses) {
            tracing::info!("delve: refused in every region, not asked again in this run");
            self.loki_refused.store(true, Ordering::Relaxed);
            self.loki_settled.store(true, Ordering::Relaxed);
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_person_with_no_manager_is_not_asked_again() {
        let client = Client::offline("test").unwrap();
        let url = "https://x.invalid/";
        // Before: the offline client fails in its own way (not a 404), and nothing is remembered.
        let first = client.manager_json("oid-1", "org manager", url).await;
        assert!(!matches!(first, Err(Error::Status { status: 404, .. })));
        // After Graph said 404 for that person, the answer comes from memory, with no request.
        let slot = client.no_manager.lock().unwrap()["oid-1"].clone();
        *slot.lock().await = true;
        for context in ["org manager", "directory manager"] {
            let again = client.manager_json("oid-1", context, url).await;
            assert!(matches!(again, Err(Error::Status { status: 404, .. })));
        }
        // Another person is asked.
        let other = client.manager_json("oid-2", "org manager", url).await;
        assert!(!matches!(other, Err(Error::Status { status: 404, .. })));
    }

    #[test]
    fn delve_refuses_when_every_region_said_403() {
        assert!(delve_refuses(&[403, 403, 403]));
        assert!(!delve_refuses(&[403, 404, 403]));
        assert!(!delve_refuses(&[403, 200]));
        assert!(!delve_refuses(&[]));
    }

    /// Cards drawn together: while the first one probes Delve the others wait, and when the probe
    /// ends in a refusal they send nothing. The offline client fails any request in another way,
    /// so a 403 "refused earlier" proves the waiter never asked.
    #[tokio::test]
    async fn cards_drawn_together_share_one_delve_probe() {
        let client = Client::offline("test").unwrap();
        let probing = client.loki_probe.clone().lock_owned().await;
        let waiter = {
            let client = client.clone();
            tokio::spawn(async move { client.loki_details("a@b.example").await })
        };
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(!waiter.is_finished(), "the card waits for the probe");
        client.loki_refused.store(true, Ordering::Relaxed);
        client.loki_settled.store(true, Ordering::Relaxed);
        drop(probing);
        match waiter.await.unwrap() {
            Err(Error::Status { status: 403, .. }) => {}
            other => panic!("wanted the remembered refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn after_a_refusal_delve_is_not_asked_again() {
        let client = Client::offline("test").unwrap();
        client.loki_refused.store(true, Ordering::Relaxed);
        // An offline client fails every request in some other way: a 403 here means none was tried.
        match client.loki_details("a@b.example").await {
            Err(Error::Status { status: 403, .. }) => {}
            other => panic!("wanted the remembered refusal, got {other:?}"),
        }
    }

    #[test]
    fn parses_work_details_from_any_source() {
        let v = json!({"person": {
            "aadObjectId": "oid",
            "workDetails": [
                {"source": "Directory", "value": {"jobTitle": "Engineer", "department": ""}},
                {"source": "Mailbox", "value": {"department": "R&D", "officeLocation": "Building 4"}}
            ],
            "enhancedWorkDetails": {"companyName": "Example Corp"}
        }});
        let d = parse_loki_person(&v);
        assert_eq!(d.job_title.as_deref(), Some("Engineer"));
        assert_eq!(d.department.as_deref(), Some("R&D"));
        assert_eq!(d.office_location.as_deref(), Some("Building 4"));
        assert_eq!(d.company.as_deref(), Some("Example Corp"));
    }

    #[test]
    fn empty_details_and_v1_shape() {
        let empty = json!({"person": {"enhancedWorkDetails": {}, "workDetails": [{"source": "Directory", "value": {}}]}});
        assert_eq!(parse_loki_person(&empty), LokiDetails::default());
        let v1 = json!({"workDetails": [{"value": {"title": "Lead"}}]});
        assert_eq!(parse_loki_person(&v1).job_title.as_deref(), Some("Lead"));
        assert_eq!(parse_loki_person(&json!(null)), LokiDetails::default());
    }

    #[test]
    fn directory_entry_and_manager() {
        assert_eq!(
            directory_user_url("00000000-0000-0000-0000-000000000003"),
            "https://graph.microsoft.com/v1.0/users/00000000-0000-0000-0000-000000000003?$select=jobTitle,department,companyName,officeLocation,businessPhones,mobilePhone"
        );
        assert_eq!(
            directory_manager_url("abc"),
            "https://graph.microsoft.com/v1.0/users/abc/manager?$select=displayName"
        );
        let user = json!({"jobTitle": "Engineer", "department": "", "officeLocation": "Building 4",
            "businessPhones": ["", "+1 555 0100"], "mobilePhone": null});
        let d = parse_directory_user(&user, Some(&json!({"displayName": "Lead Person"})));
        assert_eq!(d.job_title.as_deref(), Some("Engineer"));
        assert_eq!(d.department, None);
        assert_eq!(d.office_location.as_deref(), Some("Building 4"));
        assert_eq!(d.work_phone.as_deref(), Some("+1 555 0100"));
        assert_eq!(d.mobile_phone, None);
        assert_eq!(d.manager.as_deref(), Some("Lead Person"));
        assert_eq!(
            parse_directory_user(&json!({}), None),
            DirectoryDetails::default()
        );
    }

    #[test]
    fn org_urls_and_people() {
        assert_eq!(
            direct_reports_url("abc"),
            "https://graph.microsoft.com/v1.0/users/abc/directReports?$select=id,displayName,jobTitle&$top=100"
        );
        assert_eq!(
            org_manager_url("abc"),
            "https://graph.microsoft.com/v1.0/users/abc/manager?$select=id,displayName,jobTitle"
        );
        let v = json!({"value": [
            {"@odata.type": "#microsoft.graph.user", "id": "r1", "displayName": "Report One", "jobTitle": "Engineer"},
            {"@odata.type": "#microsoft.graph.orgContact", "id": "c1", "displayName": "A Contact"},
            {"displayName": "No Id"},
            {"id": "r2", "displayName": "Report Two", "jobTitle": ""}
        ]});
        let r = parse_direct_reports(&v);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].mri, "8:orgid:r1");
        assert_eq!(r[0].name, "Report One");
        assert_eq!(r[0].job_title.as_deref(), Some("Engineer"));
        assert_eq!(r[1].mri, "8:orgid:r2");
        assert_eq!(r[1].job_title, None);
        assert!(parse_direct_reports(&json!({})).is_empty());
        assert_eq!(
            parse_org_person(&json!({"id": "m", "displayName": "Boss"}))
                .unwrap()
                .mri,
            "8:orgid:m"
        );
    }

    #[test]
    fn own_region_comes_first() {
        assert_eq!(
            loki_prefixes("https://emea.ng.msg.teams.microsoft.com"),
            vec!["eur", "nam", "apc"]
        );
        assert_eq!(
            loki_prefixes("https://amer.ng.msg.teams.microsoft.com"),
            vec!["nam", "eur", "apc"]
        );
        assert_eq!(loki_prefixes("garbage"), vec!["nam", "eur", "apc"]);
    }
}
