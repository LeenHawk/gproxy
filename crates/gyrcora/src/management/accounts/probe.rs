use super::{Action, ManagementError, Result, Session};
use crate::engine::execution::ModelTest;

impl Session {
    /// Sends a real request with one credential, charged to this account.
    pub async fn test_model(&self, credential: &str, model: &str) -> Result<ModelTest> {
        self.authorize(Action::ManageCredentials, Some(credential))?;
        let (_, snapshot) = self.managed()?;
        let conflict = |reason: &str| ManagementError::Conflict {
            reason: reason.into(),
        };
        let mut providers = snapshot.document.providers.iter();
        let provider = providers
            .find(|p| p.credentials.iter().any(|item| item.id == credential))
            .ok_or_else(|| conflict("no published provider uses this credential"))?;
        if !provider.enabled {
            return Err(conflict("the provider is disabled"));
        }
        if self.accounting.credential_policy(credential).disabled {
            return Err(conflict("the account is disabled"));
        }
        let caller = self.caller.clone();
        Ok(snapshot
            .runtime
            .test(caller, provider, credential, model)
            .await)
    }
}
