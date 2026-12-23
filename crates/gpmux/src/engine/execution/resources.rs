//! A native reference must be bound to the selected credential in this
//! account. Listing a shared upstream must not expose another caller's IDs.
use super::exchange::invalid;
use crate::{
    Error, Resource, Route,
    billing::Identity,
    cache::Cache,
    engine::{Target, routing},
    protocol::OperationKind as Kind,
    transport::{Body, Response},
};
use serde_json::Value;

pub(super) fn check(route: &Route) -> Result<(), Error> {
    let owned = route.resources.iter().any(|resource| {
        matches!(
            (route.operation.kind(), resource),
            (
                Kind::RetrieveFile | Kind::RetrieveFileContent | Kind::DeleteFile,
                Resource::File(_)
            ) | (Kind::GetVoice | Kind::DeleteVoice, Resource::Voice(_))
                | (
                    Kind::RetrieveVideo | Kind::DownloadVideoContent | Kind::DeleteVideo,
                    Resource::Job(_)
                )
                | (
                    Kind::HangupRealtimeCall | Kind::HangupLiveSession,
                    Resource::RealtimeCall(_)
                )
        )
    });
    match route.operation.kind() {
        Kind::RetrieveFile
        | Kind::RetrieveFileContent
        | Kind::DeleteFile
        | Kind::GetVoice
        | Kind::DeleteVoice
        | Kind::RetrieveVideo
        | Kind::DownloadVideoContent
        | Kind::DeleteVideo
        | Kind::HangupRealtimeCall
        | Kind::HangupLiveSession
            if !owned =>
        {
            Err(Error::Resource(crate::resource::Error::NotFound))
        }
        _ => Ok(()),
    }
}

pub(super) async fn filter(
    cache: &dyn Cache,
    identity: &Identity,
    target: &Target,
    reply: &mut Response,
    limit: usize,
) -> Result<(), Error> {
    let (kind, resource): (_, fn(String) -> Resource) = match target.operation.kind() {
        Kind::ListFiles => ("files", Resource::File),
        Kind::ListVideos => ("videos", Resource::Job),
        Kind::ListVoices => ("voices", Resource::Voice),
        _ => return Ok(()),
    };
    super::exchange::collect(reply, limit).await?;
    let Body::Complete(bytes) = &mut reply.body else {
        return Err(Error::Unavailable);
    };
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|_| invalid(kind, "invalid resource list"))?;
    let key = if value.get("data").is_some() {
        "data"
    } else if value.get("operations").is_some() {
        "operations"
    } else {
        kind
    };
    let list = value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| invalid(kind, "missing resource list"))?;
    let owner = identity.namespace();
    let keys = list
        .iter()
        .map(|item| {
            let id = item
                .get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .ok_or_else(|| invalid(kind, "missing resource ID"))?;
            routing::resource_key(&owner, &resource(id.to_owned())).ok_or(Error::Unavailable)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut keep = cache
        .get_many(&keys)
        .await
        .map_err(|_| Error::Unavailable)?
        .into_iter();
    list.retain(|_| {
        keep.next()
            .flatten()
            .is_some_and(|v| v.value == target.credential_id.as_bytes())
    });
    if let Some(object) = value.as_object_mut() {
        // Native cursors and totals describe the provider's entire account.
        for field in [
            "first_id",
            "last_id",
            "nextPageToken",
            "next_page_token",
            "total",
            "total_count",
        ] {
            object.remove(field);
        }
        if let Some(more) = object.get_mut("has_more") {
            *more = Value::Bool(false);
        }
    }
    *bytes = value.to_string().into();
    reply.headers.remove(http::header::CONTENT_LENGTH);
    Ok(())
}
