//! Settings of v4 about the clients of the proxy and the names left out of logs.
use super::{accounts::Accounts, report::Report, source::Settings};
use crate::config::Config;
use gproxy::config::{Document, clients::origin};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
};

fn list(value: &Option<String>) -> Vec<String> {
    let text = value.as_deref().unwrap_or("[]");
    serde_json::from_str::<Option<Vec<String>>>(text)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn header(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let valid = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    (!name.is_empty() && name.chars().all(valid)).then_some(name)
}

/// As in v4, what is stored wins over the flags and variables.
pub fn settings(settings: &Settings, given: &Config, document: &mut Document, report: &mut Report) {
    let mut carry = |what: &str, value: &Option<String>, read: fn(&str) -> Option<String>| {
        let mut result = Vec::new();
        for entry in list(value) {
            match read(&entry) {
                Some(entry) if !result.contains(&entry) => result.push(entry),
                Some(_) => {}
                None => report.warn(format!("settings: {what}: left out {entry:?}")),
            }
        }
        result
    };
    let stored = |value: &Option<String>, given: &[String]| match value {
        Some(value) => Some(value.clone()),
        None => serde_json::to_string(given).ok(),
    };
    let proxies = stored(&settings.trusted_proxies, &given.trusted_proxies);
    let origins = stored(&settings.cors_origins, &given.cors_origins);
    let clients = &mut document.clients;
    clients.trusted_proxies = carry("trusted proxies", &proxies, |entry| {
        Some(entry.trim().parse::<IpAddr>().ok()?.to_string())
    });
    clients.cors_origins = carry("CORS origins", &origins, origin);
    clients.forward_headers = carry("allowed headers", &settings.allowed_headers, header);
    let names = &mut document.redaction;
    names.request_headers = carry(
        "redacted request headers",
        &settings.request_header_blacklist,
        header,
    );
    names.response_headers = carry(
        "redacted response headers",
        &settings.response_header_blacklist,
        header,
    );
    names.query_parameters = carry(
        "redacted query parameters",
        &settings.query_parameter_blacklist,
        |entry| Some(entry.trim().to_ascii_lowercase()).filter(|entry| !entry.is_empty()),
    );
    if settings.disable_log_redaction {
        report.warn("settings: v4 logged secrets in the clear. v5 always redacts them");
    }
    clients.oauth_clients.everyone = allowlist(&settings.oauth_client_allowlist)
        .map(|clients| clients.into_iter().map(str::to_owned).collect());
}

/// As in v4, anything but a list of names allows nothing.
fn allowlist(value: &Option<String>) -> Option<BTreeSet<&str>> {
    let value = value.as_deref().filter(|value| value.trim() != "null")?;
    Some(serde_json::from_str(value).unwrap_or_default())
}

/// v4 combined the lists of a user, of their teams and of their organizations.
/// v5 has one list per user, so the result is entered there.
pub fn allowlists(accounts: &Accounts, document: &mut Document, report: &mut Report) {
    let organizations: BTreeMap<&str, _> = accounts
        .organizations
        .iter()
        .filter_map(|row| Some((row.id.as_str(), allowlist(&row.oauth_client_allowlist)?)))
        .collect();
    let teams: BTreeMap<&str, _> = accounts
        .teams
        .iter()
        .filter_map(|row| Some((row.id.as_str(), allowlist(&row.oauth_client_allowlist)?)))
        .collect();
    for user in &accounts.users {
        let own = allowlist(&user.oauth_client_allowlist);
        let (member, joined) = accounts.memberships(&user.id);
        let any = |ids: BTreeSet<&str>, lists: &BTreeMap<&str, BTreeSet<&str>>| {
            let lists = ids.into_iter().filter_map(|id| lists.get(id));
            lists.fold(None::<BTreeSet<String>>, |all, list| {
                let mut all = all.unwrap_or_default();
                all.extend(list.iter().map(|client| client.to_string()));
                Some(all)
            })
        };
        let own = own.map(|list| list.into_iter().map(str::to_owned).collect());
        let levels = [own, any(member, &organizations), any(joined, &teams)];
        let allowed = levels
            .into_iter()
            .flatten()
            .reduce(|a: BTreeSet<String>, b| a.intersection(&b).cloned().collect());
        if let Some(allowed) = allowed {
            let users = &mut document.clients.oauth_clients.users;
            users.insert(user.id.clone(), allowed.into_iter().collect());
        }
    }
    if !organizations.is_empty() || !teams.is_empty() {
        report.warn(
            "OAuth clients: the lists of organizations and teams are entered for their present \
             members. Set the list of new members yourself",
        );
    }
}
