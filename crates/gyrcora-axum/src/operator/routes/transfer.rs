use super::*;
use gyrcora::standard::{ImportConfiguration, ImportPreview, ImportResult};

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/export" => export;
    post "/admin/api/operator/import/preview" => preview;
    post "/admin/api/operator/import" => import;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ExportConfiguration"))]
struct Export {
    /// Include credentials, proxy passwords and secret channel settings.
    secrets: bool,
}

/// The text of the file.
async fn export(State(op): State<Operator>, user: User, input: Body<Export>) -> Reply<String> {
    let Export { secrets } = body(input)?;
    user.configuration()?;
    user.authorize(Action::ManageCredentials, None)?;
    if secrets {
        user.authorize(Action::ManageConfiguration, None)?;
        signed_in(&user)?;
        crate::audit::detail("secrets".into());
    }
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(channels.export(&op.manager, secrets).await?))
}

/// Keys may not carry secrets between instances.
fn signed_in(user: &Session) -> Result<(), Failure> {
    if user.interactive() {
        return Ok(());
    }
    Err(Failure(ManagementError::Forbidden))
}

fn permit(user: &Session) -> Result<(), Failure> {
    user.configuration()?;
    user.authorize(Action::ManageConfiguration, None)?;
    user.authorize(Action::ManageCredentials, None)?;
    signed_in(user)
}

async fn preview(
    State(op): State<Operator>,
    user: User,
    input: Body<ImportConfiguration>,
) -> Reply<ImportPreview> {
    permit(&user)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    Ok(Json(
        channels.preview_import(&op.manager, &body(input)?).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "Import"))]
struct Import {
    /// Of the preview.
    expected_revision: i64,
    value: ImportConfiguration,
}

async fn import(
    State(op): State<Operator>,
    user: User,
    input: Body<Import>,
) -> Reply<ImportResult> {
    permit(&user)?;
    let Import {
        expected_revision,
        value,
    } = body(input)?;
    let channels = op.channels.as_ref().ok_or(ManagementError::Unavailable)?;
    crate::audit::detail(if value.replace { "replace" } else { "merge" }.into());
    let result = channels.import(&op.manager, &value, expected_revision);
    Ok(Json(result.await?))
}
