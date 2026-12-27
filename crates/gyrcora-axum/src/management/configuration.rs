use super::{ListProviders, Page, Provider, Query, Reply, Router, Selected};
use crate::contract::routes;
use axum::Json;
use gyrcora::{
    config::{Document, Preview, Status, organization::OrganizationRules},
    management::{
        Management,
        accounts::{AccountAccess, Publish, Versioned},
    },
};

routes! {
    pub(super) fn routes() -> Router;
    get "/admin/api/providers" => providers;
    get "/admin/api/config" => current;
    put "/admin/api/config" => publish;
    get "/admin/api/config/status" => status;
    post "/admin/api/config/preview" => preview;
    post "/admin/api/config/refresh" => refresh;
    get "/admin/api/account/access" => access;
    get "/admin/api/account/choices" => choices;
    get "/admin/api/account/rules" => rules;
    put "/admin/api/account/rules" => replace;
}

async fn providers(
    Selected(session): Selected,
    Query(query): Query<ListProviders>,
) -> Reply<Page<Provider>> {
    Ok(Json(session.providers(query).await?))
}

async fn current(Selected(session): Selected) -> Reply<Versioned<Document>> {
    Ok(Json(session.configuration()?))
}

async fn publish(
    Selected(session): Selected,
    Json(request): Json<Publish<Document>>,
) -> Reply<i64> {
    crate::audit::detail(session.changes(&request.value)?);
    Ok(Json(session.publish(request).await?))
}

async fn preview(
    Selected(session): Selected,
    Json(request): Json<Versioned<Document>>,
) -> Reply<Preview> {
    Ok(Json(session.preview(request).await?))
}

async fn status(Selected(session): Selected) -> Reply<Status> {
    Ok(Json(session.configuration_status().await?))
}

async fn refresh(Selected(session): Selected) -> Reply<i64> {
    Ok(Json(session.refresh().await?))
}

async fn rules(Selected(session): Selected) -> Reply<Versioned<OrganizationRules>> {
    Ok(Json(session.organization_rules()?))
}

async fn replace(
    Selected(session): Selected,
    Json(request): Json<Publish<OrganizationRules>>,
) -> Reply<i64> {
    Ok(Json(session.publish_organization_rules(request).await?))
}

async fn access(Selected(session): Selected) -> Reply<AccountAccess> {
    Ok(Json(session.access().await?))
}

async fn choices(Selected(session): Selected) -> Reply<gyrcora::config::organization::Choices> {
    Ok(Json(session.organization_choices()?))
}
