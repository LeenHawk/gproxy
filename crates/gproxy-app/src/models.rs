//! Refresh upstream candidates before serving the configured downstream catalog.
use std::collections::BTreeSet;

use gproxy_protocol::Operation;
use gproxy_seaorm::BatchConnectionTrait;

use crate::{
    App, AppError, Caller,
    admission::{credential, permission},
};

/// How long a listing waits on any one provider's upstream: Codex gives the
/// whole listing five seconds.
const REFRESH_WITHIN: std::time::Duration = std::time::Duration::from_secs(3);

impl<C: BatchConnectionTrait + Send + Sync + 'static> App<C> {
    /// Refresh, at once, the providers this caller may reach that ask to be
    /// refreshed on listing. One failed or slow upstream leaves its saved
    /// catalog in use and holds up no other.
    pub async fn refresh_model_catalog(
        &self,
        caller: &Caller,
        providers: &BTreeSet<String>,
        operation: Operation,
        model: Option<&str>,
    ) -> Result<(), AppError> {
        let data = self.data();
        permission::check_oauth_operation(caller, operation, &self.config().oauth.cli_client_ids)?;
        let allowed = match permission::allowed_providers(
            &data,
            caller,
            model,
            operation,
            providers,
            &self.config().oauth.cli_client_ids,
        ) {
            Ok(allowed) => allowed,
            // An empty catalog remains a valid list; no upstream is contacted.
            Err(AppError::Forbidden(_)) => return Ok(()),
            Err(error) => return Err(error),
        };
        let core = self.gproxy().core().snapshot();
        let credentials = credential::visible_credentials(
            &data,
            caller,
            &core.credentials.keys().cloned().collect(),
        );
        // Only a provider that asks for it is refreshed from its upstream;
        // the rest are listed as saved.
        let refreshed = allowed.into_iter().filter(|id| {
            core.providers.get(id).is_some_and(|provider| {
                provider
                    .entity
                    .config
                    .get("auto_refresh_models")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                    && provider
                        .credential_ids
                        .iter()
                        .any(|id| credentials.contains(id))
                    && provider.channel().is_some_and(|channel| {
                        !channel.local_operations().contains(&Operation::ListModels)
                    })
            })
        });
        let connectivity = self.gproxy().manage().connectivity();
        let refreshing = refreshed.map(|id| {
            let (connectivity, credentials) = (&connectivity, &credentials);
            async move {
                let refresh = connectivity.refresh_models(&id, credentials);
                match crate::rt::timeout(REFRESH_WITHIN, refresh).await {
                    Some(Ok(_)) => {}
                    Some(Err(error)) => tracing::warn!(
                        provider_id = %id, %error,
                        "model catalog refresh failed; using saved models"
                    ),
                    None => tracing::warn!(
                        provider_id = %id,
                        "model catalog refresh timed out; using saved models"
                    ),
                }
            }
        });
        futures_util::future::join_all(refreshing).await;
        Ok(())
    }
}
