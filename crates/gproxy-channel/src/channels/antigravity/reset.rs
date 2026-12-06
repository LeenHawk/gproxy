//! Banked quota resets (重置卡).
//!
//! `POST {base}/v1internal:retrieveUserQuotaSummary` with `{"project": ...}`
//! lists the account's cards in `bankedResets`, each
//! `{resetId, displayLabel, expireTime, claimable, ineligibleReason,
//! remainingCount, bucketIds}`. `bucketIds` names the summary buckets the
//! card refills (`gemini-5h`, `3p-weekly`, ...), the same ids gproxy uses for
//! the quota dimensions. The ineligible reasons the client knows are
//! `QUOTA_SUMMARY_BANKED_RESET_INELIGIBLE_REASON_USAGE_BELOW_THRESHOLD` and,
//! since CLI 1.5.25, `..._PLAN_MANAGER_ONLY` (only the plan's manager may
//! claim the card).
//!
//! A card is claimed with `POST {base}/v1internal:claimBankedQuotaReset`
//! `{project, resetId, requestId}`, which answers `{quotaSummary}`, the
//! summary after the claim. Read from CLI 1.5.18 to 1.5.25 and hub 2.36.0 to
//! 2.38.0 descriptors (`design/antigravity-1.5.25.md`); no live card has been
//! seen.

use super::{Antigravity, AntigravityConfig, apply_headers, base_url, fact, quota::bucket_label};
use crate::channel::{
    QuotaReset, QuotaResetCredits, QuotaResetOption, QuotaResetOutcome, QuotaResetRequest,
    QuotaResetResult,
};
use crate::channels::shared::code_assist;
use crate::channels::shared::code_assist::quota::iso_to_ms;
use gproxy_upstream::{CredentialContext, UpstreamError, UpstreamFuture};
use http::{HeaderMap, Method};
use serde::Deserialize;
use serde_json::{Value, json};

const PROGRAM: &str = "antigravity_banked_reset";
const REASON_PREFIX: &str = "QUOTA_SUMMARY_BANKED_RESET_INELIGIBLE_REASON_";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BankedReset {
    #[serde(default)]
    reset_id: String,
    display_label: Option<String>,
    expire_time: Option<String>,
    #[serde(default)]
    claimable: bool,
    ineligible_reason: Option<String>,
    remaining_count: Option<i64>,
    #[serde(default)]
    bucket_ids: Vec<String>,
}

impl BankedReset {
    fn option(&self) -> QuotaResetOption {
        let remaining = self.remaining_count.map(|count| count.max(0) as u64);
        let reason = if !self.claimable {
            Some(
                self.ineligible_reason
                    .as_deref()
                    .map(|reason| reason.strip_prefix(REASON_PREFIX).unwrap_or(reason))
                    .filter(|reason| !reason.is_empty() && *reason != "UNSPECIFIED")
                    .map_or_else(|| "unavailable".to_owned(), str::to_ascii_lowercase),
            )
        } else if remaining == Some(0) {
            Some("no_grant".to_owned())
        } else {
            None
        };
        QuotaResetOption {
            program: PROGRAM.into(),
            title: None,
            description: None,
            scope_labels: self
                .bucket_ids
                .iter()
                .map(|id| bucket_label(id).unwrap_or_else(|| id.clone()))
                .collect(),
            grant_id: Some(self.reset_id.clone()),
            label: self
                .display_label
                .as_deref()
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(str::to_owned),
            available_count: remaining,
            expires_at_ms: self.expire_time.as_deref().and_then(iso_to_ms),
            next_available_at_ms: None,
            usable: reason.is_none(),
            ineligible_reason: reason,
            clears: self.bucket_ids.clone(),
        }
    }
}

fn banked_resets(summary: &Value) -> Result<Vec<BankedReset>, UpstreamError> {
    let Some(resets) = summary.get("bankedResets").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let resets: Vec<BankedReset> = serde_json::from_value(resets.clone())
        .map_err(|e| UpstreamError::InvalidResponse(e.to_string()))?;
    Ok(resets
        .into_iter()
        .filter(|reset| !reset.reset_id.is_empty())
        .collect())
}

fn project<'a>(context: &CredentialContext<'a>) -> Result<&'a str, UpstreamError> {
    fact(&context.credential, "project_id").ok_or_else(|| {
        UpstreamError::InvalidRequest("the credential has no Code Assist project".into())
    })
}

async fn post(
    context: &CredentialContext<'_>,
    method: &str,
    body: Value,
) -> Result<Value, UpstreamError> {
    let config = AntigravityConfig::from_view(context.provider)?;
    let token = super::access_token(&context.credential)?;
    let mut headers = HeaderMap::new();
    apply_headers(&mut headers, &config, token)?;
    let (status, _, bytes) = code_assist::send(
        context.client,
        Method::POST,
        &format!("{}/v1internal:{method}", base_url(context.provider)),
        headers,
        Some(body.to_string().into_bytes()),
    )
    .await?;
    if !status.is_success() {
        return Err(UpstreamError::UpstreamResponse {
            status,
            body: bytes,
        });
    }
    serde_json::from_slice(&bytes).map_err(|e| UpstreamError::InvalidResponse(e.to_string()))
}

async fn summary(context: &CredentialContext<'_>, project: &str) -> Result<Value, UpstreamError> {
    post(
        context,
        "retrieveUserQuotaSummary",
        json!({ "project": project }),
    )
    .await
}

impl QuotaReset for Antigravity {
    fn credits<'a>(
        &'a self,
        context: CredentialContext<'a>,
    ) -> UpstreamFuture<'a, QuotaResetCredits> {
        Box::pin(async move {
            let project = project(&context)?;
            let resets = banked_resets(&summary(&context, project).await?)?;
            let options: Vec<_> = resets.iter().map(BankedReset::option).collect();
            Ok(QuotaResetCredits {
                credit_expirations_ms: Vec::new(),
                available_count: Some(
                    options
                        .iter()
                        .filter_map(|option| option.available_count)
                        .sum(),
                ),
                expires_at_ms: options.iter().filter_map(|o| o.expires_at_ms).min(),
                options,
            })
        })
    }

    fn reset<'a>(
        &'a self,
        context: CredentialContext<'a>,
        request: QuotaResetRequest<'a>,
    ) -> UpstreamFuture<'a, QuotaResetResult> {
        Box::pin(async move {
            if request.program.is_some_and(|program| program != PROGRAM) {
                return Err(UpstreamError::InvalidRequest(
                    "unknown reset program".into(),
                ));
            }
            let reset_id = request
                .grant_id
                .filter(|id| !id.is_empty())
                .ok_or_else(|| UpstreamError::InvalidRequest("select a reset card".into()))?;
            let project = project(&context)?;
            // Revalidate the chosen card against a fresh summary, as the
            // client only offers a claim on a card reported `claimable`.
            let resets = banked_resets(&summary(&context, project).await?)?;
            let Some(choice) = resets.iter().find(|reset| reset.reset_id == reset_id) else {
                return Ok(QuotaResetResult {
                    outcome: QuotaResetOutcome::NoCredit,
                    windows_reset: None,
                    clears: Some(Vec::new()),
                    reason: None,
                });
            };
            let option = choice.option();
            if !option.usable {
                return Ok(QuotaResetResult {
                    outcome: QuotaResetOutcome::Ineligible,
                    windows_reset: None,
                    clears: Some(Vec::new()),
                    reason: option.ineligible_reason,
                });
            }
            post(
                &context,
                "claimBankedQuotaReset",
                json!({
                    "project": project,
                    "resetId": reset_id,
                    "requestId": request.redeem_request_id,
                }),
            )
            .await?;
            Ok(QuotaResetResult {
                outcome: QuotaResetOutcome::Reset,
                windows_reset: (!option.clears.is_empty()).then_some(option.clears.len() as u64),
                // The card names the buckets it refills; with none named,
                // only refresh the reading instead of reopening every window.
                clears: Some(option.clears),
                reason: None,
            })
        })
    }
}
