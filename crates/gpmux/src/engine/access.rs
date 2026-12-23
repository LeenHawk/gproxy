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
