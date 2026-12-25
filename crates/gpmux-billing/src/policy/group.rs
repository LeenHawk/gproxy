use super::Error;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    User,
    Provider,
    PublicModel,
    UpstreamModel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Group<M> {
    /// Letters, digits and underscores, so expressions can name it.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub members: Vec<M>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProviderMember {
    Id(String),
    /// Every current and future instance of this channel type.
    Channel(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ModelMember {
    Id(String),
    Prefix(String),
    /// The whole name, where `*` is any run of characters and `?` exactly one.
    Glob(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct UpstreamMember {
    pub provider: String,
    pub model: ModelMember,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GroupConfig {
    pub users: Vec<Group<String>>,
    pub providers: Vec<Group<ProviderMember>>,
    pub public_models: Vec<Group<ModelMember>>,
    pub upstream_models: Vec<Group<UpstreamMember>>,
}

/// Group IDs in effect when a call was admitted. Store with the call.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GroupRefs {
    pub revision: u64,
    pub users: Vec<String>,
    pub providers: Vec<String>,
    pub public_models: Vec<String>,
    pub upstream_models: Vec<String>,
}

#[derive(Clone, Debug, Default)]
struct Index(HashMap<String, Vec<String>>);

impl Index {
    fn add(&mut self, member: &str, group: &str) {
        self.0.entry(member.into()).or_default().push(group.into());
    }

    fn get(&self, member: &str) -> impl Iterator<Item = &str> {
        self.0.get(member).into_iter().flatten().map(String::as_str)
    }
}

#[derive(Clone, Debug, Default)]
struct Models {
    exact: Index,
    prefixes: Vec<(String, String)>,
    globs: Vec<(String, String)>,
}

impl Models {
    fn add(&mut self, member: &ModelMember, group: &str) {
        match member {
            ModelMember::Id(id) => self.exact.add(id, group),
            ModelMember::Prefix(prefix) => self.prefixes.push((prefix.clone(), group.into())),
            ModelMember::Glob(name) if !name.contains(['*', '?']) => self.exact.add(name, group),
            ModelMember::Glob(pattern) => self.globs.push((pattern.clone(), group.into())),
        }
    }

    fn get(&self, model: &str) -> Vec<&str> {
        let prefixes = self.prefixes.iter();
        let globs = self.globs.iter();
        let matched = prefixes
            .filter(|(prefix, _)| model.starts_with(prefix.as_str()))
            .chain(globs.filter(|(pattern, _)| glob(pattern, model)));
        unique(
            self.exact
                .get(model)
                .chain(matched.map(|(_, group)| group.as_str())),
        )
    }
}

fn glob(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.as_bytes(), name.as_bytes());
    let (mut p, mut n) = (0, 0);
    // Where to go on when the last `*` has to take one more byte.
    let mut retry = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                retry = Some((p, n));
            }
            Some(b'?') => {
                p += 1;
                n += 1;
                // The rest of a multi-byte character.
                while name.get(n).is_some_and(|byte| byte & 0xC0 == 0x80) {
                    n += 1;
                }
            }
            Some(byte) if *byte == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((after, from)) = &mut retry else {
                    return false;
                };
                *from += 1;
                (p, n) = (*after, *from);
            }
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

fn unique<'a>(groups: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut groups: Vec<_> = groups.collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

/// Reverse index from an object to the groups containing it.
#[derive(Clone, Debug, Default)]
pub struct Groups {
    known: HashMap<GroupKind, HashSet<String>>,
    users: Index,
    providers: Index,
    channels: Index,
    public_models: Models,
    upstream_models: HashMap<String, Models>,
}

impl Groups {
    pub(super) fn new(config: &GroupConfig) -> Result<Self, Error> {
        let mut index = Self::default();
        for group in &config.users {
            index.define(GroupKind::User, &group.id)?;
            for user in &group.members {
                index.users.add(user, &group.id);
            }
        }
        for group in &config.providers {
            index.define(GroupKind::Provider, &group.id)?;
            for member in &group.members {
                match member {
                    ProviderMember::Id(id) => index.providers.add(id, &group.id),
                    ProviderMember::Channel(channel) => index.channels.add(channel, &group.id),
                }
            }
        }
        for group in &config.public_models {
            index.define(GroupKind::PublicModel, &group.id)?;
            for member in &group.members {
                index.public_models.add(member, &group.id);
            }
        }
        for group in &config.upstream_models {
            index.define(GroupKind::UpstreamModel, &group.id)?;
            for member in &group.members {
                let models = index.upstream_models.entry(member.provider.clone());
                models.or_default().add(&member.model, &group.id);
            }
        }
        Ok(index)
    }

    fn define(&mut self, kind: GroupKind, id: &str) -> Result<(), Error> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(Error::GroupId(id.into()));
        }
        if !self.known.entry(kind).or_default().insert(id.into()) {
            return Err(Error::Duplicate(id.into()));
        }
        Ok(())
    }

    pub(super) fn check(&self, owner: &str, kind: GroupKind, group: &str) -> Result<(), Error> {
        if self.known.get(&kind).is_some_and(|ids| ids.contains(group)) {
            return Ok(());
        }
        Err(Error::UnknownGroup {
            owner: owner.into(),
            kind,
            group: group.into(),
        })
    }

    pub(super) fn set_user(&mut self, user: String, groups: Vec<String>) -> Result<(), Error> {
        for group in &groups {
            self.check(&user, GroupKind::User, group)?;
        }
        self.users.0.insert(user, groups);
        Ok(())
    }

    pub fn user(&self, id: &str) -> Vec<&str> {
        unique(self.users.get(id))
    }

    pub fn provider(&self, id: &str, channel: &str) -> Vec<&str> {
        unique(self.providers.get(id).chain(self.channels.get(channel)))
    }

    pub fn public_model(&self, id: &str) -> Vec<&str> {
        self.public_models.get(id)
    }

    pub fn upstream_model(&self, provider: &str, model: &str) -> Vec<&str> {
        self.upstream_models
            .get(provider)
            .map_or_else(Vec::new, |models| models.get(model))
    }
}
