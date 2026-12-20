//! Per-credential quota.
//!
//! Models share quota by family, not per model: every `MODEL_PROVIDER_GOOGLE`
//! model draws on one allowance and every other model (Claude, GPT-OSS) on
//! another (live probing, 2026-09-26: a Gemini request moved every Google
//! model's reading together and nothing else; a Claude request the rest).
//! Each family can have a 5-hour and a weekly window.
//!
//! The windows come from `POST {base}/v1internal:retrieveUserQuotaSummary`
//! with the credential's `{"project": ...}` (403 `SUBSCRIPTION_REQUIRED`
//! without it). It answers per family group with one bucket per window:
//! `bucketId` `gemini-5h`, `gemini-weekly`, `3p-5h`, `3p-weekly`, each with
//! `remainingFraction` (the share LEFT) and `resetTime`. A free account
//! reports only the weekly buckets. A bucket marked `disabled` is not an
//! allowance (the 5-hour bucket once the weekly one is spent reads
//! `remainingFraction: 1, disabled: true`), so it yields no reading and the
//! weekly bucket keeps blocking.
//!
//! Which models belong to a family comes from the catalogue call,
//! `POST {base}/v1internal:fetchAvailableModels` with `{"project": ...}`, whose entries
//! name their `modelProvider` and carry a `quotaInfo` for the family's
//! tightest window. When the summary is not served (404/405/501, no
//! project, or no bucket read), that `quotaInfo` stands in: the window is
//! told apart by how far off its reset is, since an idle 5-hour window
//! floats at now + 5h. Internal models (`chat_*`, `tab_*`) report no
//! `resetTime` and belong to no family. Code Assist reports no rate-limit
//! response headers, so there is no `QuotaHeaders`.

use super::{
    Antigravity, AntigravityConfig, apply_headers, base_url, catalog_request, fact, models,
};
use crate::channel::{
    QuotaDimension, QuotaEntry, QuotaMetric, QuotaModel, QuotaQuery, QuotaScope, QuotaSnapshot,
    QuotaTracking, QuotaWindow, classify_by_id,
};
use crate::channels::shared::code_assist;
use crate::channels::shared::code_assist::quota::{iso_to_ms, used_percent};
use gproxy_upstream::{
    CredentialContext, CredentialView, ProviderView, UpstreamError, UpstreamFuture,
};
use http::{HeaderMap, Method, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::borrow::Cow;

const FIVE_HOURS: i64 = 5 * 60 * 60;
const WEEK: i64 = 7 * 24 * 60 * 60;
const GOOGLE_PROVIDER: &str = "MODEL_PROVIDER_GOOGLE";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Google,
    ThirdParty,
}

impl Family {
    const ALL: [Self; 2] = [Self::Google, Self::ThirdParty];

    /// The `bucketId` prefix the summary uses.
    fn prefix(self) -> &'static str {
        match self {
            Self::Google => "gemini",
            Self::ThirdParty => "3p",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Google => "Gemini models",
            Self::ThirdParty => "Claude and GPT models",
        }
    }

    fn of(model_id: &str, model: &Value) -> Self {
        match model.get("modelProvider").and_then(Value::as_str) {
            Some(GOOGLE_PROVIDER) => Self::Google,
            Some(_) => Self::ThirdParty,
            // A payload without providers: Google's own models are Gemini.
            None if model_id.starts_with("gemini") => Self::Google,
            None => Self::ThirdParty,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Span {
    FiveHours,
    Weekly,
}

impl Span {
    const ALL: [Self; 2] = [Self::FiveHours, Self::Weekly];

    fn suffix(self) -> &'static str {
        match self {
            Self::FiveHours => "5h",
            Self::Weekly => "weekly",
        }
    }

    fn seconds(self) -> i64 {
        match self {
            Self::FiveHours => FIVE_HOURS,
            Self::Weekly => WEEK,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::FiveHours => "5h window",
            Self::Weekly => "weekly window",
        }
    }
}

/// `gemini-5h`, `3p-weekly`: the summary's own bucket ids.
fn bucket_id(family: Family, span: Span) -> String {
    format!("{}-{}", family.prefix(), span.suffix())
}

fn label(family: Family, span: Span) -> String {
    format!("{} {}", family.label(), span.label())
}

/// The display label of a summary bucket id gproxy knows, e.g. `gemini-5h`.
pub(super) fn bucket_label(id: &str) -> Option<String> {
    Family::ALL
        .into_iter()
        .flat_map(|family| Span::ALL.map(|span| (family, span)))
        .find(|(family, span)| bucket_id(*family, *span) == id)
        .map(|(family, span)| label(family, span))
}

impl QuotaModel for Antigravity {
    fn allows_paid_usage(&self, credential: CredentialView<'_>, dimension: &str) -> bool {
        credential
            .metadata
            .get("allow_paid_usage")
            .and_then(Value::as_bool)
            == Some(true)
            && Family::ALL.into_iter().any(|family| {
                Span::ALL
                    .into_iter()
                    .any(|span| dimension == bucket_id(family, span))
            })
    }

    /// Every account may have all four windows; their models arrive with
    /// each reading.
    fn dimensions(&self, _: ProviderView<'_>, _: CredentialView<'_>) -> Vec<QuotaDimension> {
        Family::ALL
            .into_iter()
            .flat_map(|family| Span::ALL.map(|span| (family, span)))
            .map(|(family, span)| QuotaDimension {
                id: bucket_id(family, span),
                label: Some(label(family, span)),
                scope: QuotaScope::Unknown,
                operations: None,
                metric: QuotaMetric::Unit("percent".into()),
                window: QuotaWindow::Rolling {
                    seconds: span.seconds(),
                },
                limit: Some(Decimal::ONE_HUNDRED),
                tracking: QuotaTracking::Reported,
                blocking: true,
            })
            .collect()
    }

    /// A window covers exactly the models its reading listed.
    fn classify<'d>(
        &self,
        declared: &'d [QuotaDimension],
        entry: &QuotaEntry,
    ) -> Option<Cow<'d, QuotaDimension>> {
        let dimension = classify_by_id(declared, entry)?;
        if dimension.scope != QuotaScope::Unknown
            || !matches!(entry.model_scope, QuotaScope::Models(_))
        {
            return Some(dimension);
        }
        let mut dimension = dimension.into_owned();
        dimension.scope = entry.model_scope.clone();
        Some(Cow::Owned(dimension))
    }
}

/// A `quotaInfo` reading: percent used, and the reset in milliseconds.
type Reading = (Option<Decimal>, i64);

/// Each family's catalogue members, and its most used `quotaInfo` reading.
/// Members move together, so any one reads for the family; the most used
/// is taken in case a reading lands between two members' updates.
struct Catalogue {
    members: [(Family, Vec<String>, Option<Reading>); 2],
}

impl Catalogue {
    fn read(body: &[u8]) -> Result<Self, UpstreamError> {
        let catalogue = models::quota_info(body)?;
        let mut members = Family::ALL.map(|family| (family, Vec::new(), None));
        for (model_id, model) in &catalogue {
            let Some(quota) = model.get("quotaInfo").filter(|value| value.is_object()) else {
                continue;
            };
            let Some(reset) = code_assist::text(quota, "resetTime").and_then(iso_to_ms) else {
                continue;
            };
            let id = code_assist::model_id(model_id).to_owned();
            let used = quota
                .get("remainingFraction")
                .and_then(Value::as_f64)
                .and_then(used_percent);
            let family = Family::of(&id, model);
            let (_, ids, reading) = members
                .iter_mut()
                .find(|(candidate, ..)| *candidate == family)
                .expect("every family is listed");
            ids.push(id);
            if reading.is_none_or(|(most, _): Reading| used > most) {
                *reading = Some((used, reset));
            }
        }
        for (_, ids, _) in &mut members {
            ids.sort();
        }
        Ok(Self { members })
    }

    fn scope(&self, family: Family) -> QuotaScope {
        self.members
            .iter()
            .find(|(candidate, ..)| *candidate == family)
            .map(|(_, ids, _)| ids.clone())
            .filter(|ids| !ids.is_empty())
            .map_or(QuotaScope::Unknown, QuotaScope::Models)
    }

    /// The stand-in when there is no summary: one window per family, the
    /// span told apart by the distance to its reset.
    fn entries(&self, now_ms: i64) -> Vec<QuotaEntry> {
        self.members
            .iter()
            .filter_map(|(family, ids, reading)| {
                let (used, reset) = (*reading)?;
                let span = if reset - now_ms > (FIVE_HOURS + 10 * 60) * 1000 {
                    Span::Weekly
                } else {
                    Span::FiveHours
                };
                Some(code_assist::quota::window(
                    bucket_id(*family, span),
                    Some(label(*family, span)),
                    QuotaScope::Models(ids.clone()),
                    used,
                    None,
                    Some(reset),
                ))
            })
            .collect()
    }
}

/// The summary's buckets as windows, scoped to the catalogue's families.
/// Unknown buckets and disabled ones yield nothing.
pub(super) fn summary_entries(body: &[u8], catalogue: Option<&[u8]>) -> Vec<QuotaEntry> {
    let Ok(summary) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let catalogue = catalogue.and_then(|body| Catalogue::read(body).ok());
    let mut entries = Vec::new();
    for bucket in summary
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("buckets").and_then(Value::as_array))
        .flatten()
    {
        let Some(id) = code_assist::text(bucket, "bucketId") else {
            continue;
        };
        let Some((family, span)) = Family::ALL
            .into_iter()
            .flat_map(|family| Span::ALL.map(|span| (family, span)))
            .find(|(family, span)| bucket_id(*family, *span) == id)
        else {
            continue;
        };
        if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let used = bucket
            .get("remainingFraction")
            .and_then(Value::as_f64)
            .and_then(used_percent);
        let reset = code_assist::text(bucket, "resetTime").and_then(iso_to_ms);
        entries.push(code_assist::quota::window(
            id.to_owned(),
            Some(label(family, span)),
            catalogue
                .as_ref()
                .map_or(QuotaScope::Unknown, |catalogue| catalogue.scope(family)),
            used,
            None,
            reset,
        ));
    }
    entries
}

/// A summary endpoint the deployment does not serve.
fn unserved(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    )
}

impl QuotaQuery for Antigravity {
    fn query<'a>(&'a self, context: CredentialContext<'a>) -> UpstreamFuture<'a, QuotaSnapshot> {
        Box::pin(async move {
            let config = AntigravityConfig::from_view(context.provider)?;
            let (url, headers, body) =
                catalog_request(&config, context.provider, &context.credential)?;
            let (status, _, catalogue) = code_assist::send(
                context.client,
                Method::POST,
                &url,
                headers,
                Some(body.to_vec()),
            )
            .await?;
            if !status.is_success() {
                return Err(UpstreamError::UpstreamResponse {
                    status,
                    body: catalogue,
                });
            }

            let mut entries = Vec::new();
            if let Some(project) = fact(&context.credential, "project_id") {
                let token = super::access_token(&context.credential)?;
                let mut headers = HeaderMap::new();
                apply_headers(&mut headers, &config, token)?;
                let (status, _, summary) = code_assist::send(
                    context.client,
                    Method::POST,
                    &format!(
                        "{}/v1internal:retrieveUserQuotaSummary",
                        base_url(context.provider)
                    ),
                    headers,
                    Some(json!({ "project": project }).to_string().into_bytes()),
                )
                .await?;
                if status.is_success() {
                    entries = summary_entries(&summary, Some(&catalogue));
                } else if !unserved(status) {
                    return Err(UpstreamError::UpstreamResponse {
                        status,
                        body: summary,
                    });
                }
            }
            if entries.is_empty() {
                entries = Catalogue::read(&catalogue)?.entries(code_assist::unix_now_ms());
            }
            Ok(QuotaSnapshot {
                // The host stamps receipt; the payload carries no time.
                observed_at_ms: 0,
                entries,
            })
        })
    }
}

/// Code Assist's refusal for a model allowance used up names the wait only in
/// prose, as Go prints a duration: "You have exhausted your capacity on this
/// model. Your quota will reset after 3h19m30s." Read that sentence when the
/// structured fields gave no wait, so the model rests until it returns instead
/// of being asked again every few minutes.
pub(super) fn classify_rejection(
    context: crate::channel::RejectionContext<'_>,
) -> Option<crate::channel::Rejection> {
    use crate::channel::{Rejection, RejectionKind};
    let standard = crate::channel::standard_rejection(context);
    if standard.is_some_and(|r| {
        !matches!(
            r.kind,
            RejectionKind::RateLimited | RejectionKind::QuotaExhausted
        )
    }) {
        return standard;
    }
    if let Some(known) = standard.filter(|r| r.retry_after.is_some()) {
        // A stated wait stands; only the kind is corrected.
        return Some(match third_party_quota(context.body) {
            true => Rejection {
                kind: RejectionKind::QuotaExhausted,
                ..known
            },
            false => known,
        });
    }
    let after = quota_reset_after(context.body);
    if after.is_none() && !third_party_quota(context.body) {
        return standard;
    }
    Some(Rejection {
        kind: RejectionKind::QuotaExhausted,
        retry_after: after,
        model_scoped: true,
    })
}

/// "third-party quota reached" is a used-up allowance even when the reply
/// carries no structured error metadata; CLI 1.6.0 stopped treating it as a
/// passing rate limit.
fn third_party_quota(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .as_ref()
        .and_then(crate::channel::error_object)
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|message| {
            message
                .to_ascii_lowercase()
                .contains("third-party quota reached")
        })
}

/// A written wait beyond this is not believed.
const LONGEST_RESET: std::time::Duration = std::time::Duration::from_secs(8 * 24 * 60 * 60);

fn quota_reset_after(body: &[u8]) -> Option<std::time::Duration> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = crate::channel::error_object(&value)?
        .get("message")?
        .as_str()?;
    const MARK: &str = "quota will reset after ";
    let at = message.to_ascii_lowercase().find(MARK)? + MARK.len();
    let rest = &message[at..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | 'h' | 'm' | 's')))
        .unwrap_or(rest.len());
    // The sentence's own full stop is not part of the duration.
    let duration = rest[..end].trim_end_matches('.');
    crate::channel::go_duration(duration).filter(|d| !d.is_zero() && *d <= LONGEST_RESET)
}
