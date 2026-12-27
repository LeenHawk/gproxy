//! Apply the vendor's own reading of an error body.
use super::{Account, Provider, operations};
use crate::{Reason, Refusal, Target};
use gproxy_channel::channel::{RejectionContext, RejectionKind, retry_after};
use gyrcora_protocol::OperationKind;
use http::{HeaderMap, StatusCode};

impl Provider {
    /// `body` can be cut off. None if the answer says nothing about the
    /// credential. A server error is ambiguous and never a refusal.
    pub fn refusal(
        &self,
        target: &Target,
        status: StatusCode,
        headers: &HeaderMap,
        body: &[u8],
        now_ms: i64,
    ) -> Option<Refusal> {
        if !status.is_client_error() {
            return None;
        }
        let rejection = self.channel.classify_rejection(RejectionContext {
            status,
            headers,
            body,
            operation: operations::key(target.operation, true)?,
            upstream_model: target.model.as_deref(),
            now_ms,
        });
        let mentions = |words: &[&str]| {
            let body = String::from_utf8_lossy(body).to_ascii_lowercase();
            words.iter().any(|word| body.contains(word))
        };
        let plain = Refusal::from_status(status, headers);
        let reason = match rejection.map(|r| r.kind) {
            Some(RejectionKind::RateLimited) => Reason::RateLimited,
            Some(RejectionKind::QuotaExhausted) => Reason::QuotaExhausted,
            Some(RejectionKind::Credit) => Reason::Credit,
            Some(RejectionKind::ModelUnserved) => Reason::ModelUnserved,
            // Anthropic reports a revoked login as a missing permission.
            Some(RejectionKind::Auth)
                if status != StatusCode::FORBIDDEN
                    || mentions(&["oauth token has been revoked"]) =>
            {
                Reason::Unauthorized
            }
            Some(RejectionKind::Auth) => Reason::Denied,
            // OpenAI calls an expired token an invalid request as well.
            Some(RejectionKind::Request) => match plain {
                Some(plain) if !mentions(&["content_policy"]) => return Some(plain),
                _ => Reason::Request,
            },
            None => match status {
                StatusCode::FORBIDDEN
                    if mentions(&[
                        "policy",
                        "guideline",
                        "moderation",
                        "safety",
                        "content_filter",
                        "flagged",
                    ]) =>
                {
                    Reason::Request
                }
                StatusCode::FORBIDDEN => Reason::Denied,
                // The ID of a file or job belongs to one account.
                StatusCode::NOT_FOUND
                    if target.model.is_some()
                        && matches!(
                            target.operation.kind(),
                            OperationKind::GenerateContent
                                | OperationKind::CountTokens
                                | OperationKind::CreateEmbedding
                                | OperationKind::BatchEmbedContents
                                | OperationKind::CreateImage
                                | OperationKind::CreateSpeech
                                | OperationKind::Rerank
                        ) =>
                {
                    Reason::Denied
                }
                _ => return plain,
            },
        };
        Some(Refusal {
            retry_after: rejection
                .and_then(|r| r.retry_after)
                .or_else(|| retry_after(headers, now_ms)),
            model_only: rejection.is_some_and(|r| r.model_scoped),
            ..Refusal::new(reason)
        })
    }

    pub fn renewable(&self, account: &Account) -> bool {
        self.channel
            .credential_refresh()
            .is_some_and(|refresh| refresh.supports(&account.view(&self.id)))
    }
}
