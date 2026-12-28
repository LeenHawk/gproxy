//! Single-process store for embedding. Nothing survives a restart.
use crate::{
    IssuerError, Result,
    store::{Access, Client, Decision, Digest, Entry, Kind, Lookup, Store, TrustedIssuer},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard},
};

#[derive(Debug, Default)]
struct State {
    clients: HashMap<String, Client>,
    issuers: HashMap<String, TrustedIssuer>,
    assertions: HashMap<Digest, i64>,
    entries: HashMap<Digest, Entry>,
    /// Device entries by user code.
    user_codes: HashMap<String, Digest>,
    revoked: HashSet<String>,
}

impl State {
    fn add_client(&mut self, client: Client) -> Result<()> {
        if self.clients.contains_key(&client.id) {
            return Err(IssuerError::invalid_client_metadata("duplicate client id"));
        }
        self.clients.insert(client.id.clone(), client);
        Ok(())
    }

    fn live(&self, entry: &Entry) -> bool {
        entry
            .kind
            .grant()
            .is_none_or(|g| !self.revoked.contains(&g.id))
    }
}

/// Configured clients accept any subject authenticated by the host.
#[derive(Debug)]
pub struct MemoryStore {
    state: Mutex<State>,
}

impl MemoryStore {
    pub fn new(clients: impl IntoIterator<Item = Client>) -> Result<Self> {
        let mut state = State::default();
        for client in clients {
            client.validate()?;
            state.add_client(client)?;
        }
        Ok(Self {
            state: Mutex::new(state),
        })
    }

    /// Add an external issuer, or replace it to rotate keys or change workloads.
    pub fn trust(&self, issuer: TrustedIssuer) -> Result<()> {
        self.lock()?.issuers.insert(issuer.issuer.clone(), issuer);
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| IssuerError::server_error("authorization store unavailable"))
    }

    /// Release expired requests and families. Used secrets remain identifiable
    /// while any descendant token could still be used.
    pub fn prune(&self, now_ms: i64) -> Result<()> {
        let mut state = self.lock()?;
        let State {
            entries,
            user_codes,
            revoked,
            assertions,
            ..
        } = &mut *state;
        assertions.retain(|_, expires_at_ms| *expires_at_ms > now_ms);
        let live: HashSet<_> = entries
            .values()
            .filter(|e| !e.consumed && e.expires_at_ms > now_ms)
            .filter_map(|e| e.kind.grant().map(|g| g.id.clone()))
            .collect();
        entries.retain(|_, e| {
            if let Some(grant) = e.kind.grant() {
                if revoked.contains(&grant.id) {
                    return false;
                }
                if e.consumed && !matches!(e.kind, Kind::Device(_)) {
                    return live.contains(&grant.id);
                }
            }
            e.expires_at_ms > now_ms
        });
        user_codes.retain(|_, hash| entries.contains_key(hash));
        revoked.clear();
        Ok(())
    }
}

impl Store for MemoryStore {
    async fn client(&self, id: &str) -> Result<Option<Client>> {
        Ok(self.lock()?.clients.get(id).cloned())
    }
    async fn register(&self, client: Client) -> Result<()> {
        self.lock()?.add_client(client)
    }
    async fn trusted_issuer(&self, issuer: &str) -> Result<Option<TrustedIssuer>> {
        Ok(self.lock()?.issuers.get(issuer).cloned())
    }
    async fn allowed(
        &self,
        user_id: Option<&str>,
        client_id: &str,
        scopes: &[String],
        resources: &[String],
    ) -> Result<bool> {
        Ok(user_id != Some("")
            && self.lock()?.clients.get(client_id).is_some_and(|c| {
                c.check_scopes(scopes).is_ok() && resources.iter().all(|r| c.resources.contains(r))
            }))
    }
    async fn resolve_access(&self, digest: Digest, now_ms: i64) -> Result<Option<Access>> {
        let state = self.lock()?;
        // Registered clients are never changed or removed.
        let Some(Entry {
            kind: Kind::Access(grant),
            expires_at_ms,
            ..
        }) = state.entries.get(&digest)
        else {
            return Ok(None);
        };
        Ok(
            (*expires_at_ms > now_ms && !state.revoked.contains(&grant.id)).then(|| Access {
                grant: grant.clone(),
                expires_at_ms: *expires_at_ms,
            }),
        )
    }

    async fn insert(&self, entry: Entry) -> Result<()> {
        let mut state = self.lock()?;
        if state.entries.contains_key(&entry.digest) {
            return Err(IssuerError::server_error("duplicate credential"));
        }
        if let Kind::Device(device) = &entry.kind {
            if state.user_codes.contains_key(&device.user_code) {
                return Err(IssuerError::server_error("duplicate user code"));
            }
            state
                .user_codes
                .insert(device.user_code.clone(), entry.digest);
        }
        state.entries.insert(entry.digest, entry);
        Ok(())
    }
    async fn find(&self, lookup: Lookup<'_>) -> Result<Option<Entry>> {
        let state = self.lock()?;
        let entry = match lookup {
            Lookup::Digest(hash) => state.entries.get(&hash),
            Lookup::UserCode(code) => state
                .user_codes
                .get(code)
                .and_then(|hash| state.entries.get(hash)),
        };
        Ok(entry.filter(|e| state.live(e)).cloned())
    }
    async fn poll_device(
        &self,
        digest: Digest,
        client_id: &str,
        now_ms: i64,
    ) -> Result<Option<Entry>> {
        let mut state = self.lock()?;
        let Some(entry) = state.entries.get_mut(&digest) else {
            return Ok(None);
        };
        let Kind::Device(d) = &mut entry.kind else {
            return Ok(None);
        };
        if d.client_id != client_id {
            return Ok(None);
        }
        if !entry.consumed && entry.expires_at_ms > now_ms && d.decision != Decision::Denied {
            d.polling.advance(now_ms)?;
        }
        Ok(Some(entry.clone()))
    }
    async fn decide(&self, hash: Digest, decision: Decision, now_ms: i64) -> Result<bool> {
        let mut state = self.lock()?;
        let Some(Entry {
            kind: Kind::Device(d),
            expires_at_ms,
            ..
        }) = state.entries.get_mut(&hash)
        else {
            return Ok(false);
        };
        if *expires_at_ms <= now_ms || d.decision != Decision::Pending {
            return Ok(false);
        }
        d.decision = decision;
        Ok(true)
    }
    async fn exchange(
        &self,
        source: &Entry,
        access: Entry,
        refresh: Option<Entry>,
        now_ms: i64,
    ) -> Result<bool> {
        let mut state = self.lock()?;
        let State {
            entries, revoked, ..
        } = &mut *state;
        let Some(current) = entries.get_mut(&source.digest) else {
            return Ok(false);
        };
        if current
            .kind
            .grant()
            .is_some_and(|g| revoked.contains(&g.id))
        {
            return Ok(false);
        }
        if current.consumed {
            if let Kind::Code { grant, .. } | Kind::Refresh(grant) = &current.kind {
                revoked.insert(grant.id.clone());
            }
            return Ok(false);
        }
        // Poll timing may change between approval and redemption. The grant
        // binding and expiry are immutable once the device is approved.
        if current.kind.grant() != source.kind.grant() || current.expires_at_ms <= now_ms {
            return Ok(false);
        }
        current.consumed = true;
        for token in [Some(access), refresh].into_iter().flatten() {
            entries.insert(token.digest, token);
        }
        Ok(true)
    }
    async fn derive_access(&self, source: Digest, access: Entry, now_ms: i64) -> Result<bool> {
        let mut state = self.lock()?;
        let Some(original) = state.entries.get(&source) else {
            return Ok(false);
        };
        let (Kind::Access(grant), Kind::Access(derived)) = (&original.kind, &access.kind) else {
            return Ok(false);
        };
        if grant.id != derived.id || original.expires_at_ms <= now_ms || !state.live(original) {
            return Ok(false);
        }
        state.entries.insert(access.digest, access);
        Ok(true)
    }
    async fn redeem_assertion(
        &self,
        assertion: Digest,
        expires_at_ms: i64,
        access: Entry,
    ) -> Result<bool> {
        let mut state = self.lock()?;
        if state.assertions.contains_key(&assertion) {
            return Ok(false);
        }
        state.assertions.insert(assertion, expires_at_ms);
        state.entries.insert(access.digest, access);
        Ok(true)
    }
    async fn revoke(&self, id: &str) -> Result<()> {
        self.lock()?.revoked.insert(id.to_owned());
        Ok(())
    }
}
