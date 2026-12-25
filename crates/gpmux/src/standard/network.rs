//! Bind each distinct connection once. Most providers need only one endpoint.
use super::*;
use crate::engine::execution::endpoint::{SendRequest, Upgrade};
use std::collections::HashMap;

impl Channels {
    pub(super) async fn bind_network(
        &self,
        provider: &Provider,
        profile: Arc<Bound>,
        network: &Network,
    ) -> Result<Arc<dyn Endpoint>, ManagementError> {
        let mut compiled = HashMap::<ConnectionConfig, Arc<dyn Endpoint>>::new();
        let mut overrides = HashMap::new();
        let base = network.connection(&profile.connection, Some(provider), None)?;
        let default = self
            .endpoint(provider, &profile, &network.clients, &base)
            .await?;
        for credential in &provider.credentials {
            let Some(binding) = &credential.network else {
                continue;
            };
            let config = network.connection(&profile.connection, Some(provider), Some(binding))?;
            if config == base {
                continue;
            }
            let endpoint = match compiled.get(&config) {
                Some(endpoint) => endpoint.clone(),
                None => {
                    let endpoint = self
                        .endpoint(provider, &profile, &network.clients, &config)
                        .await?;
                    compiled.insert(config, endpoint.clone());
                    endpoint
                }
            };
            overrides.insert(credential.id.clone(), endpoint);
        }
        if overrides.is_empty() {
            return Ok(default);
        }
        Ok(Arc::new(PerCredential { default, overrides }))
    }

    pub(super) async fn endpoint(
        &self,
        provider: &Provider,
        profile: &Arc<Bound>,
        clients: &ClientPool,
        config: &ConnectionConfig,
    ) -> Result<Arc<dyn Endpoint>, ManagementError> {
        let auth = Auth {
            credentials: self.credentials.clone(),
            profile: profile.clone(),
        };
        if profile.vendor.is_some() {
            let bound = self
                .vendor_profile(&provider.id, profile, clients, config)
                .await?;
            return Ok(Arc::new(vendor::Vendor::new(
                bound,
                provider,
                auth,
                self.observer.clone(),
            )));
        }
        let (client, socket) = self
            .clients_for(profile, &profile.channel, clients, config)
            .await?;
        Ok(Arc::new(Standard {
            operations: wire::operations(&profile.channel, socket.is_some()),
            auth,
            client,
            socket,
        }))
    }
}

struct PerCredential {
    default: Arc<dyn Endpoint>,
    overrides: HashMap<String, Arc<dyn Endpoint>>,
}
impl PerCredential {
    fn for_target(&self, target: &Target) -> &dyn Endpoint {
        self.overrides
            .get(&target.credential_id)
            .unwrap_or(&self.default)
            .as_ref()
    }
}

impl Endpoint for PerCredential {
    fn operations(&self, model: Option<&str>) -> &[Operation] {
        self.default.operations(model)
    }
    fn serves(&self, model: Option<&str>, operation: Operation, stream: bool) -> bool {
        self.default.serves(model, operation, stream)
    }
    fn usage_supplement(&self) -> Option<Arc<dyn crate::metering::Supplement>> {
        self.default.usage_supplement()
    }
    fn tracks_exchanges(&self) -> bool {
        self.default.tracks_exchanges()
    }
    fn generation_requirements(
        &self,
        model: Option<&str>,
        operation: Operation,
    ) -> crate::convert::generation::Requirements {
        self.default.generation_requirements(model, operation)
    }
    fn renew(
        &self,
        target: &Target,
        refused: i64,
    ) -> futures_util::future::BoxFuture<'static, bool> {
        self.for_target(target).renew(target, refused)
    }
    fn supports_socket(&self) -> bool {
        self.default.supports_socket()
    }
    fn prepare(
        &self,
        target: &Target,
        request: Request,
        log: Option<Capture>,
    ) -> Result<SendRequest, Failure> {
        self.for_target(target).prepare(target, request, log)
    }
    fn handshake(
        &self,
        target: &Target,
        request: Handshake,
        log: Option<Capture>,
    ) -> Result<Upgrade, Failure> {
        self.for_target(target).handshake(target, request, log)
    }
}
