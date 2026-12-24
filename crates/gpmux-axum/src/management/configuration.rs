use super::{ListProviders, Page, Provider, Query, Reply, Router, Selected};
use crate::contract::routes;
use axum::{Json, extract::Path};
use gpmux::{
    config::{Document, Preview, Status, organization::OrganizationRules},
    management::{
        Management,
        accounts::{History, Publish, Rollback, Versioned},
    },
    store::ConfigRevision,
};

routes! {
    pub(super) fn routes() -> Router;
    get "/admin/api/providers" => providers;
    get "/admin/api/config" => current;
    put "/admin/api/config" => publish;
    get "/admin/api/config/status" => status;
    post "/admin/api/config/preview" => preview;
    get "/admin/api/config/history" => history;
    get "/admin/api/config/history/{revision}" => revision;
    post "/admin/api/config/rollback" => rollback;
    post "/admin/api/config/refresh" => refresh;
    get "/admin/api/account/offers" => offers;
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
    Ok(Json(session.configuration(None).await?))
}

async fn publish(
    Selected(session): Selected,
    Json(request): Json<Publish<Document>>,
) -> Reply<i64> {
    Ok(Json(session.publish(request).await?))
}

async fn preview(
    Selected(session): Selected,
    Json(request): Json<Versioned<Document>>,
) -> Reply<Preview> {
    Ok(Json(session.preview(request).await?))
}

async fn history(
    Selected(session): Selected,
    Query(query): Query<History>,
) -> Reply<Page<ConfigRevision>> {
    Ok(Json(session.configuration_history(query).await?))
}

async fn revision(
    Selected(session): Selected,
    Path(revision): Path<i64>,
) -> Reply<Versioned<Document>> {
    Ok(Json(session.configuration(Some(revision)).await?))
}

async fn status(Selected(session): Selected) -> Reply<Status> {
    Ok(Json(session.configuration_status().await?))
}

async fn refresh(Selected(session): Selected) -> Reply<i64> {
    Ok(Json(session.refresh().await?))
}

async fn rollback(Selected(session): Selected, Json(request): Json<Rollback>) -> Reply<i64> {
    Ok(Json(session.rollback(request).await?))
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

async fn offers(Selected(session): Selected) -> Reply<gpmux::config::organization::Offers> {
    Ok(Json(session.organization_offers()?))
}
