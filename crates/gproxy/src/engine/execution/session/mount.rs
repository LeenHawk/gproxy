use super::Session;
use crate::{Route, engine::routing::Provider};

/// The one provider that may serve a session. Its models can be named without
/// the provider in front.
#[derive(Debug, Clone)]
pub struct Mount {
    provider: String,
    prefix: String,
}

impl Mount {
    pub fn new(provider: &str, name: &str) -> Self {
        Self {
            provider: provider.to_owned(),
            prefix: format!("{name}/"),
        }
    }

    pub(crate) fn admits(&self, provider: &str) -> bool {
        self.provider == provider
    }

    /// The public model as this mount shows it.
    pub(crate) fn short<'a>(&self, product: &'a str) -> &'a str {
        product
            .strip_prefix(&self.prefix)
            .filter(|name| !name.is_empty())
            .unwrap_or(product)
    }

    fn full(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }
}

impl Session {
    pub(in crate::engine::execution) fn providers(&self) -> impl Iterator<Item = &Provider> {
        let mount = self.mount.as_deref();
        let providers = self.runtime.router.providers();
        providers.filter(move |p| mount.is_none_or(|mount| mount.admits(&p.id)))
    }

    /// Put the public model in place of its short name.
    pub(in crate::engine::execution) fn expand_model(&self, route: &mut Route) {
        let (Some(mount), Some(name)) = (&self.mount, &route.model) else {
            return;
        };
        let full = mount.full(name);
        if self.providers().any(|p| p.models.contains_key(&full)) {
            route.model = Some(full);
        }
    }
}
