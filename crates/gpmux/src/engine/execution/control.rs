//! Parse management paths once. An upstream ID pins the request. A gateway ID
//! is scoped by the authenticated caller and never sent to a provider.
use super::{Session, background, conversation, interaction, records::Records, session::Verified};
use crate::{
    Error, Reply, Resource, Route, api::invalid, engine::access::Access,
    protocol::OperationKind as Kind, transport::Request,
};
use http::Method;

pub(super) enum Local {
    Conversation { id: String, item: Option<String> },
    Job(String),
}

pub(super) fn path(
    kind: Kind,
    request: &Request,
    resources: &mut Vec<Resource>,
) -> Result<Option<Local>, Error> {
    use Kind::*;
    let path = &request.path;
    let (collection, method, suffix) = match kind {
        RetrieveInteraction => ("interactions", Method::GET, ""),
        DeleteInteraction => ("interactions", Method::DELETE, ""),
        CancelInteraction => ("interactions", Method::POST, "/cancel"),
        RetrieveResponse => ("responses", Method::GET, ""),
        DeleteResponse => ("responses", Method::DELETE, ""),
        CancelResponse => ("responses", Method::POST, "/cancel"),
        RetrieveConversation => ("conversations", Method::GET, ""),
        UpdateConversation => ("conversations", Method::POST, ""),
        DeleteConversation => ("conversations", Method::DELETE, ""),
        ListConversationItems => ("conversations", Method::GET, "/items"),
        CreateConversationItems => ("conversations", Method::POST, "/items"),
        RetrieveConversationItem => ("conversations", Method::GET, "/items/"),
        DeleteConversationItem => ("conversations", Method::DELETE, "/items/"),
        _ => return Ok(None),
    };
    let bad = || invalid("path", "invalid resource path or method");
    let (_, path) = path
        .rsplit_once(&format!("/{collection}/"))
        .ok_or_else(bad)?;
    let valid = |id: &str| {
        !matches!(id, "" | "." | "..")
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~'))
    };
    let (id, item) = if suffix == "/items/" {
        let (id, item) = path.split_once(suffix).ok_or_else(bad)?;
        if !valid(item) {
            return Err(bad());
        }
        (id, Some(item))
    } else {
        (path.strip_suffix(suffix).ok_or_else(bad)?, None)
    };
    if request.method != method || !valid(id) {
        return Err(bad());
    }
    let (resource, local) = match collection {
        "interactions" => (
            Resource::Interaction(id.into()),
            interaction::issued(id).then(|| Local::Job(id.into())),
        ),
        "responses" => (
            Resource::Response(id.into()),
            crate::convert::state::issued_at(id).map(|_| Local::Job(id.into())),
        ),
        _ => (
            Resource::Conversation(id.into()),
            conversation::issued(id).then(|| Local::Conversation {
                id: id.into(),
                item: item.map(str::to_owned),
            }),
        ),
    };
    if local.is_some() {
        resources.retain(|r| r != &resource);
    } else if !resources.contains(&resource) {
        resources.push(resource);
    }
    Ok(local)
}

impl Session {
    /// A connection-local warm-up never dispatches to a provider.
    pub(super) async fn check_local(&self, route: &Route) -> Result<Verified, Error> {
        let rt = &self.runtime;
        let verified = self.entrance.verify(&rt.store).await?;
        let caller = rt
            .accounting
            .caller(&verified.caller, verified.grant.as_ref())
            .map_err(Error::Accounting)?;
        let access = Access::new(
            &caller,
            route.operation.kind().as_str(),
            route.model.as_deref(),
        )
        .map_err(|_| Error::Forbidden)?;
        self.local_access(route, &access).await?;
        Ok(verified)
    }

    pub(super) async fn local_access(
        &self,
        route: &Route,
        access: &Access<'_>,
    ) -> Result<(), Error> {
        access.local(&self.runtime.router)?;
        if !route.resources.is_empty() {
            super::managed::Files::new(&self.runtime, access.identity())
                .authorize(&route.resources, access, &self.runtime.router)
                .await?;
        }
        Ok(())
    }

    pub(super) async fn manage(
        &self,
        local: Local,
        route: &Route,
        mut request: Request,
        verified: &Verified,
        access: &Access<'_>,
    ) -> Result<Reply, Error> {
        self.local_access(route, access).await?;
        let records = Records::new(&self.runtime, &verified.caller.identity);
        let response = match local {
            Local::Conversation { id, item } => {
                let owned = conversation::open(&records, &id).await?;
                if route.operation.kind() == Kind::CreateConversationItems {
                    super::exchange::json_object(&mut request, records.limit, false).await?;
                    let mut resources = Vec::new();
                    super::managed::Files::constrain(route.operation, &request, &mut resources)?;
                    if !resources.is_empty() {
                        super::managed::Files::new(&self.runtime, access.identity())
                            .authorize(&resources, access, &self.runtime.router)
                            .await?;
                    }
                }
                owned
                    .manage(
                        &records,
                        &id,
                        route.operation.kind(),
                        item.as_deref(),
                        request,
                    )
                    .await?
            }
            Local::Job(id) => {
                background::manage(
                    &records,
                    route.operation.kind(),
                    &id,
                    request,
                    self.archive(verified, None),
                )
                .await?
            }
        };
        Ok(Reply {
            target: None,
            response,
        })
    }
}
