//! Bind authentication, admission and target selection once per logical call.
use crate::{
    billing::{
        Identity,
        policy::{self, Denial},
    },
    observability, rewrite, scheduler,
};

/// Keep the authenticated account on both sides of an exchange.
pub fn attribution(caller: &Identity) -> observability::Identity {
    observability::Identity {
        user_id: Some(caller.user_id.clone()),
        organization_id: caller.organization_id.clone(),
        key_id: caller.key_id().map(str::to_owned),
        grant_id: caller.grant_id().map(str::to_owned),
    }
}

pub struct Access<'a> {
    caller: &'a policy::Caller<'a>,
    request: policy::Request<'a>,
    operation: &'a str,
    model: Option<&'a str>,
}

impl<'a> Access<'a> {
    pub fn new(
        caller: &'a policy::Caller<'a>,
        operation: &'a str,
        model: Option<&'a str>,
    ) -> Result<Self, Denial<'a>> {
        Ok(Self {
            caller,
            request: caller.request(operation, model)?,
            operation,
            model,
        })
    }

    pub fn identity(&self) -> &Identity {
        self.caller.identity()
    }

    /// Authorize gateway-owned work without planning a dispatch. A scoped
    /// rule must have a single provider and credential satisfying all bounds.
    pub fn local(&self, catalog: &super::routing::Router) -> Result<(), crate::Error> {
        if self.request.allows_local() {
            return Ok(());
        }
        self.authorize_in(catalog, None, None)
    }

    /// Whether the caller may use this model of the provider.
    pub fn serves(&self, catalog: &super::routing::Router, provider: &str, model: &str) -> bool {
        catalog
            .providers()
            .filter(|node| node.id == provider)
            .any(|node| {
                let candidate = policy::Candidate {
                    provider: &node.id,
                    channel: &node.channel,
                    upstream_model: Some(model),
                };
                self.request.authorize(candidate).is_ok()
                    && node
                        .credentials
                        .iter()
                        .any(|c| self.caller.can_use_credential(&c.id))
            })
    }

    /// Visibility of a source copy is independent of permission to generate
    /// on its provider. The destination still needs full authorization.
    pub fn visible(&self, provider: Option<&str>, credential: &str) -> Result<(), crate::Error> {
        if !self.caller.can_use_credential(credential)
            || provider.is_some_and(|id| !self.caller.can_use_provider(id))
        {
            return Err(crate::Error::Forbidden);
        }
        Ok(())
    }

    /// A retained file or upload belongs to a specific credential. Never
    /// authorize it using an unrelated credential that happens to be enabled.
    pub fn held(
        &self,
        catalog: &super::routing::Router,
        provider: Option<&str>,
        credential: &str,
    ) -> Result<(), crate::Error> {
        self.visible(provider, credential)?;
        if provider.is_some() && self.request.allows_local() {
            return Ok(());
        }
        self.authorize_in(catalog, provider, Some(credential))
    }

    fn authorize_in(
        &self,
        catalog: &super::routing::Router,
        provider: Option<&str>,
        credential: Option<&str>,
    ) -> Result<(), crate::Error> {
        for node in catalog.providers() {
            if provider.is_some_and(|id| id != node.id) {
                continue;
            }
            let permits = |model: Option<&str>| {
                let candidate = policy::Candidate {
                    provider: &node.id,
                    channel: &node.channel,
                    upstream_model: model,
                };
                self.request.authorize(candidate).is_ok()
            };
            let permitted = match self.model {
                Some(product) => node.natives(product).any(|model| permits(Some(model))),
                None => permits(None),
            };
            if permitted
                && node.credentials.iter().any(|c| {
                    credential.is_none_or(|id| id == c.id) && self.caller.can_use_credential(&c.id)
                })
            {
                return Ok(());
            }
        }
        Err(crate::Error::Forbidden)
    }

    pub fn strategy(&self) -> Option<policy::Selected<'a>> {
        self.request.strategy()
    }

    pub fn scheduling(&self, streaming: bool) -> scheduler::Request<'_> {
        let identity = self.caller.identity();
        scheduler::Request {
            user: &identity.user_id,
            organization: identity.organization_id.as_deref(),
            user_groups: self.caller.groups(),
            model_groups: self.request.model_groups(),
            model: self.model,
            operation: self.operation,
            streaming,
        }
    }

    /// Reuse one rule selection for all providers. Credentials are checked
    /// separately so a provider with several credentials is evaluated once.
    pub fn rules(&self) -> policy::Applicable<'_, 'a> {
        self.request.applicable()
    }

    pub fn target(
        &self,
        candidate: policy::Candidate<'a>,
    ) -> Result<policy::Target<'a>, Denial<'a>> {
        self.request.authorize(candidate)
    }

    pub fn groups(&self, target: &policy::Target<'_>) -> policy::GroupRefs {
        self.request.group_refs(target)
    }

    /// Pass the result to prepare_with. When an edit changes the effective
    /// model, authorize the new target before sending any bytes.
    pub fn facts<'b>(
        &'b self,
        target: &'b policy::Target<'a>,
        credential: &'b str,
    ) -> Result<rewrite::Facts<'b>, Denial<'a>> {
        if !self.caller.can_use_credential(credential) {
            return Err(Denial::Restricted);
        }
        let identity = self.caller.identity();
        let candidate = target.candidate();
        Ok(rewrite::Facts {
            user: Some(&identity.user_id),
            organization: identity.organization_id.as_deref(),
            user_groups: self.caller.groups(),
            model_groups: self.request.model_groups(),
            provider_groups: target.provider_groups(),
            upstream_groups: target.model_groups(),
            channel: Some(candidate.channel),
            provider: Some(candidate.provider),
            model: candidate.upstream_model,
            credential_id: Some(credential),
            ..Default::default()
        })
    }
}
