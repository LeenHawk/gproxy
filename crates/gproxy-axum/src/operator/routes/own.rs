//! Upstream credentials of the selected account.
use super::*;
use crate::management::Selected;
use channels::{Finish, Finished, Started, Subject, Taken, begin, import, random};
use gproxy::{
    channel::builtin::LoginRequest,
    management::accounts::{OwnCredential, OwnProvider, credential_label},
    standard::Channels,
};

routes! {
    pub(in crate::operator) fn routes() -> Router<Operator>;
    get "/admin/api/account/credentials" => list;
    post "/admin/api/account/credentials" => add;
    get "/admin/api/account/credentials/providers" => providers;
    post "/admin/api/account/credentials/login" => start;
    post "/admin/api/account/credentials/finish" => finish;
    put "/admin/api/account/credentials/{id}/enabled" => enable;
    delete "/admin/api/account/credentials/{id}" => delete_own;
}

impl Operator {
    fn connections(&self) -> Result<&Channels, ManagementError> {
        self.channels.as_deref().ok_or(ManagementError::Unavailable)
    }
}

async fn list(Selected(session): Selected) -> Reply<Vec<OwnCredential>> {
    Ok(Json(session.own_credentials().await?))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct OpenProvider {
    #[serde(flatten)]
    provider: OwnProvider,
    /// It takes a plain key instead of a vendor account.
    generic: bool,
}

async fn providers(
    State(op): State<Operator>,
    Selected(session): Selected,
) -> Reply<Vec<OpenProvider>> {
    let channels = op.connections()?;
    let mut found = Vec::new();
    for provider in session.credential_providers()? {
        let (profile, _) = session.credential_profile(&provider.id)?;
        found.push(OpenProvider {
            generic: channels.generic(profile).await?,
            provider,
        });
    }
    Ok(Json(found))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
struct AddCredential {
    provider: String,
    label: Option<String>,
    secret: Option<String>,
    auth_kind: Option<String>,
    fields: Option<BTreeMap<String, String>>,
}

async fn add(
    State(op): State<Operator>,
    Selected(session): Selected,
    request: Body<AddCredential>,
) -> Result<Created<Json<Version>>, Failure> {
    let request = body(request)?;
    let label = credential_label(request.label)?;
    let channels = op.connections()?;
    let (profile, channel) = session.credential_profile(&request.provider)?;
    let generic = channels.generic(profile).await?;
    let secret = import(
        op.public_url().as_deref(),
        None,
        (!generic).then(|| channel.to_owned()),
        request.secret,
        request.auth_kind,
        request.fields,
    )?;
    check_destination(&secret)?;
    let stored = store(&op, &session, &request.provider, label, &secret).await?;
    Ok(Created(Json(stored)))
}

/// A service account names the address that receives its signed requests. The
/// gateway must not send them where a user points it.
fn check_destination(secret: &str) -> Result<(), Failure> {
    let value: serde_json::Value = serde_json::from_str(secret).unwrap_or_default();
    let named = [&value["token_uri"], &value["secret"]["token_uri"]];
    let trusted = |uri: &str| {
        url::Url::parse(uri).is_ok_and(|uri| {
            uri.scheme() == "https"
                && uri.port().is_none()
                && uri
                    .host_str()
                    .is_some_and(|host| host.ends_with(".googleapis.com"))
        })
    };
    let mut uris = named.into_iter().filter_map(|uri| uri.as_str());
    if uris.any(|uri| !uri.trim().is_empty() && !trusted(uri)) {
        return Err(invalid("token_uri", "expected an address of Google"));
    }
    Ok(())
}

/// Nothing stays behind if the credential cannot be published.
async fn store(
    op: &Operator,
    session: &Session,
    provider: &str,
    label: Option<String>,
    secret: &str,
) -> Result<Version, Failure> {
    let id = format!("{provider}-{}", &random()?[..12]);
    crate::audit::object(&id);
    let Json(stored) = put_secret(op, id, secret, None).await?;
    let adopted = session
        .adopt_credential(op.connections()?, provider, &stored.id, label)
        .await;
    if let Err(error) = adopted {
        op.store().delete_credential(&stored.id).await?;
        return Err(error.into());
    }
    Ok(stored)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
struct AddLogin {
    provider: String,
    label: Option<String>,
    flow: LoginRequest,
}

async fn start(
    State(op): State<Operator>,
    Selected(session): Selected,
    headers: HeaderMap,
    request: Body<AddLogin>,
) -> Reply<Started> {
    let request = body(request)?;
    let subject = Subject::Own {
        owner: session.credential_owner(None)?,
        label: credential_label(request.label)?,
        provider: request.provider.clone(),
    };
    let (profile, _) = session.credential_profile(&request.provider)?;
    let snapshot = op.manager.snapshot();
    let provider = op.connections()?.new_account(&snapshot, profile).await?;
    let started = begin(&op, &headers, &provider, request.flow, subject).await?;
    Ok(Json(started))
}

async fn finish(
    State(op): State<Operator>,
    Selected(session): Selected,
    headers: HeaderMap,
    request: Body<Finish>,
) -> Reply<Finished> {
    let account = session.credential_owner(None)?;
    let mut target = None;
    let taken = Taken::take(&op, &headers, body(request)?, |subject| match subject {
        Subject::Own {
            owner,
            provider,
            label,
        } if *owner == account => {
            target = Some((provider.clone(), label.clone()));
            true
        }
        _ => false,
    })?;
    let (provider, label) = target.ok_or(ManagementError::NotFound)?;
    let (profile, _) = session.credential_profile(&provider)?;
    let snapshot = op.manager.snapshot();
    let vendor = op.connections()?.new_account(&snapshot, profile).await?;
    Ok(Json(match taken.finish(&op, &vendor).await? {
        Err(interval_secs) => Finished::Pending { interval_secs },
        Ok(secret) => Finished::Ready {
            credential: store(&op, &session, &provider, label, &secret).await?,
        },
    }))
}

async fn enable(
    Selected(session): Selected,
    Path(id): Path<String>,
    request: Body<Enabled>,
) -> Done {
    let enabled = body(request)?.enabled;
    session.enable_own_credential(&id, enabled).await?;
    Ok(NoContent)
}

async fn delete_own(Selected(session): Selected, Path(id): Path<String>) -> Done {
    session.remove_own_credential(&id).await?;
    Ok(NoContent)
}
