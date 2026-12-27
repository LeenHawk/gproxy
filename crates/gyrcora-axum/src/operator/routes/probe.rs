//! Tests a model with one credential. This spends real quota.
use super::*;
use gyrcora::engine::execution::ModelTest;

routes! {
    pub(super) fn routes() -> Router<Operator>;
    post "/admin/api/operator/credentials/{id}/test" => test;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "TestModel"))]
struct Test {
    /// The vendor's name of the model.
    model: String,
}

async fn test(user: User, Path(id): Path<String>, request: Body<Test>) -> Reply<ModelTest> {
    user.authorize(Action::ManageCredentials, Some(&id))?;
    let request = body(request)?;
    let model = request.model.trim();
    if model.is_empty() || model.len() > 256 || model.chars().any(char::is_control) {
        return Err(invalid("model", "expected the name of a model"));
    }
    Ok(Json(user.test_model(&id, model).await?))
}
