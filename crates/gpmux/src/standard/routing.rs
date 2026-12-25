//! The operation table of a provider before it is published.
use super::{Channels, OpenAiApi};
use crate::{
    config::{Manager, OperationRoute, OperationRouteRow, Provider},
    engine::execution,
    management::ManagementError,
    protocol::Dialect,
};
use std::collections::BTreeMap;

impl Channels {
    /// The routes of a provider from before it had any. They are empty unless
    /// its profile still has an `openai_api`. None without a known profile.
    pub(super) async fn legacy_routes(
        &self,
        provider: &Provider,
    ) -> Result<Option<BTreeMap<String, OperationRoute>>, ManagementError> {
        let Some(name) = &provider.profile else {
            return Ok(None);
        };
        let profile = match self.profile(name).await {
            Ok(profile) => profile,
            // Reported when the provider is built.
            Err(ManagementError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let excluded = match profile.openai_api {
            OpenAiApi::Both => return Ok(Some(BTreeMap::new())),
            OpenAiApi::Chat => Dialect::OpenAiResponses,
            OpenAiApi::Responses => Dialect::OpenAiChat,
        };
        let clients = &self.defaults.clients;
        let endpoint = self
            .endpoint(provider, &profile, clients, &profile.connection)
            .await?;
        Ok(Some(execution::excluding(
            endpoint.as_ref(),
            provider.upstream_models(),
            excluded,
        )))
    }

    /// `model` is a native model name, including alternative route members. The saved
    /// profile is enough: nothing is sent and no credential is read.
    pub async fn operation_routes(
        &self,
        manager: &Manager,
        mut provider: Provider,
        model: Option<&str>,
    ) -> Result<Vec<OperationRouteRow>, ManagementError> {
        let invalid = |field: &str, reason: &str| ManagementError::InvalidField {
            field: format!("providers.{}.{field}", provider.id),
            reason: reason.to_owned(),
        };
        let name = provider
            .profile
            .as_deref()
            .ok_or_else(|| invalid("profile", "a profile is required"))?;
        let profile = self.profile(name).await?;
        if profile.provider_id != provider.id || profile.channel != provider.channel {
            return Err(invalid(
                "channel",
                "connection belongs to a different provider or channel type",
            ));
        }
        if provider.operation_routes.is_none() {
            provider.operation_routes = self.legacy_routes(&provider).await?;
        }
        let model = model.map(str::to_owned);
        // Capabilities are compiled for the routed models only.
        provider.models = model.iter().map(|m| (m.clone(), m.clone())).collect();
        provider.model_routes.clear();
        // The draft can name client profiles that are not published yet. They
        // select a connection, not what the channel supports.
        provider.network = None;
        provider.credentials.clear();
        let network = manager.snapshot().network.clone();
        let endpoint = self.bind_network(&provider, profile, &network).await?;
        Ok(execution::rows(
            endpoint.as_ref(),
            model.as_deref(),
            provider.operation_routes.as_ref(),
        ))
    }
}
