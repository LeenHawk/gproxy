//! Vocabulary files for local token counts. Their binding is configuration.
use super::{Action, Body, Done, Reply, User, body};
use crate::{contract::routes, operator::Operator};
use axum::{
    Json, Router,
    extract::{Path, State},
    response::NoContent,
};
use gyrcora::{HubVocabulary, Vocabularies, VocabularyKind};
use serde::Deserialize;

/// A vocabulary of 64 MiB as a JSON string, where quotes are escaped.
pub(super) const MAX_UPLOAD: usize = 128 << 20;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/tokenizers" => list;
    post "/admin/api/operator/tokenizers/download" => download;
    post "/admin/api/operator/tokenizers/upload" => upload;
    delete "/admin/api/operator/tokenizers/files/{kind}/{id}" => remove;
    put "/admin/api/operator/tokenizers/token" => set_token;
    delete "/admin/api/operator/tokenizers/token" => remove_token;
}

async fn list(State(operator): State<Operator>, user: User) -> Reply<Vocabularies> {
    user.authorize(Action::ViewConfiguration, None)?;
    let tokenizers = operator.manager.snapshot().tokenizers.clone();
    Ok(Json(tokenizers.vocabularies().await?))
}

async fn download(
    State(operator): State<Operator>,
    user: User,
    input: Body<HubVocabulary>,
) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let source = body(input)?;
    operator.manager.snapshot().tokenizers.download(&source)?;
    Ok(NoContent)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct UploadVocabulary {
    name: String,
    /// The text of a `tokenizer.json` file.
    content: String,
}

async fn upload(
    State(operator): State<Operator>,
    user: User,
    input: Body<UploadVocabulary>,
) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let UploadVocabulary { name, content } = body(input)?;
    let tokenizers = operator.manager.snapshot().tokenizers.clone();
    tokenizers.upload(&name, content.into()).await?;
    Ok(NoContent)
}

async fn remove(
    State(operator): State<Operator>,
    user: User,
    Path((kind, id)): Path<(VocabularyKind, String)>,
) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let tokenizers = operator.manager.snapshot().tokenizers.clone();
    tokenizers.delete(kind, &id).await?;
    Ok(NoContent)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct DownloadToken {
    token: String,
}

async fn set_token(
    State(operator): State<Operator>,
    user: User,
    input: Body<DownloadToken>,
) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let token = body(input)?.token;
    let tokenizers = operator.manager.snapshot().tokenizers.clone();
    tokenizers.set_token(Some(&token)).await?;
    Ok(NoContent)
}

async fn remove_token(State(operator): State<Operator>, user: User) -> Done {
    user.authorize(Action::ManageConfiguration, None)?;
    let tokenizers = operator.manager.snapshot().tokenizers.clone();
    tokenizers.set_token(None).await?;
    Ok(NoContent)
}
