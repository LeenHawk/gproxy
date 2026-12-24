//! Parse management paths once. An upstream ID pins the request. A gateway ID
//! is scoped by the authenticated caller and never sent to a provider.
use super::{
    Session, background, conversation, exchange::invalid, interaction, records::Records,
    session::Verified,
};
use crate::{
    Error, Reply, Resource, Route,
    engine::{Path, Target, access::Access},
    protocol::OperationKind as Kind,
    scheduler::CandidateId,
    transport::Request,
};
use http::Method;

pub(super) enum Local {
    Conversation,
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
    let id = if suffix == "/items/" {
        let (id, item) = path.split_once(suffix).ok_or_else(bad)?;
        if !valid(item) {
            return Err(bad());
        }
        id
    } else {
        path.strip_suffix(suffix).ok_or_else(bad)?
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
            id.starts_with("conv_gw_").then_some(Local::Conversation),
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
    /// Local operations still require an allowed provider and credential for
    /// the requested product. No dispatch, upstream quota or sale is created.
    pub(super) async fn local_target(
        &self,
        route: &Route,
        access: &Access<'_>,
    ) -> Result<Target, Error> {
        let rt = &self.runtime;
        let plan = rt
            .router
            .plan(route, access, rt.cache.as_ref(), |_| Some(Path::Native))
            .await?;
        Ok(plan
            .get(CandidateId(0))
            .ok_or(Error::NoTarget)?
            .target
            .clone())
    }

    pub(super) async fn manage(
        &self,
        local: Local,
        route: &Route,
        request: Request,
        verified: &Verified,
        access: &Access<'_>,
    ) -> Result<Reply, Error> {
        let target = self.local_target(route, access).await?;
        let records = Records::new(&self.runtime, &verified.caller.identity);
        let response = match local {
            Local::Conversation => conversation::manage(records, request).await?,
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
        Ok(Reply { target, response })
    }
}
