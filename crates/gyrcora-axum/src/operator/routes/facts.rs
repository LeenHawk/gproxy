//! Metadata of upstream models, which model lists pass on to clients.
use super::*;
use gyrcora::store::{Facts, ModelFacts};

const MAX_FACTS: usize = 1 << 20;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    get "/admin/api/operator/models" => list;
    get "/admin/api/operator/models/metadata" => read;
    put "/admin/api/operator/models/metadata" => write;
}

/// The facts a table can show. The rest can be long.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ModelSummary"))]
struct Summary {
    provider: String,
    model: String,
    display_name: Option<String>,
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
    /// The operator set some of the facts.
    edited: bool,
}

async fn list(State(op): State<Operator>, user: User) -> Reply<Vec<Summary>> {
    user.authorize(Action::ViewConfiguration, None)?;
    let snapshot = op.manager.snapshot();
    let ids: Vec<_> = snapshot
        .document
        .providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect();
    let rows = op.manager.store().model_facts(&ids).await?;
    let summary = |row: ModelFacts| {
        let facts = row.merged();
        let number = |name: &str| facts.get(name).and_then(serde_json::Value::as_u64);
        Summary {
            display_name: facts
                .get("display_name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            context_window: number("context_window"),
            max_output_tokens: number("max_output_tokens"),
            edited: !row.own.is_empty(),
            provider: row.provider,
            model: row.model,
        }
    };
    Ok(Json(rows.into_iter().map(summary).collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "ModelQuery"))]
struct Which {
    provider: String,
    model: String,
}

async fn read(
    State(op): State<Operator>,
    user: User,
    Query(which): Query<Which>,
) -> Reply<ModelFacts> {
    user.authorize(Action::ViewConfiguration, None)?;
    let store = op.manager.store();
    let found = store.model_fact(&which.provider, &which.model).await?;
    Ok(Json(found.unwrap_or_else(|| ModelFacts {
        provider: which.provider,
        model: which.model,
        ..Default::default()
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "SetModelFacts"))]
struct Write {
    provider: String,
    model: String,
    /// Replaces what the operator set before.
    #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
    own: Facts,
}

async fn write(State(op): State<Operator>, user: User, request: Body<Write>) -> Done {
    let request = body(request)?;
    user.authorize(Action::ManageProviders, Some(&request.provider))?;
    let snapshot = op.manager.snapshot();
    let known = snapshot
        .document
        .providers
        .iter()
        .any(|provider| provider.id == request.provider);
    if !known {
        return Err(Failure(ManagementError::NotFound));
    }
    if request.model.trim().is_empty() {
        return Err(invalid("model", "must not be empty"));
    }
    if serde_json::to_vec(&request.own).map_or(0, |text| text.len()) > MAX_FACTS {
        return Err(invalid("own", "must not exceed 1 MB"));
    }
    crate::audit::object(&format!("{}/{}", request.provider, request.model));
    let store = op.manager.store();
    store
        .set_model_facts(&request.provider, &[(request.model, request.own)])
        .await?;
    Ok(NoContent)
}
