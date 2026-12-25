use crate::{
    Result, Store,
    config::archive,
    database,
    entity::{
        assertion, client, config, config_history, credential, entry, revocation, sealing_key,
        trusted_issuer, user,
    },
    logs::entity::{blob, blob_ref, body, garbage, link, record, segment},
    usage,
};
use sea_orm::{ConnectionTrait, DbBackend, sea_query::Index};

impl Store {
    /// Create what the entities define and the database lacks. Safe to call
    /// from every instance at startup.
    pub async fn sync_schema(&self) -> Result<()> {
        let tx = self.begin().await?;
        if tx.get_database_backend() == DbBackend::Postgres {
            tx.execute_unprepared("SELECT pg_advisory_xact_lock(7381240519)")
                .await
                .map_err(database)?;
        }
        self.db
            .get_schema_builder()
            .register(config::Entity)
            .register(config_history::Entity)
            .register(credential::Entity)
            .register(crate::entity::channel_profile::Entity)
            .register(crate::entity::proxy_revision::Entity)
            .register(sealing_key::Entity)
            .register(user::Entity)
            .register(client::Entity)
            .register(crate::entity::client_seed::Entity)
            .register(crate::entity::model_facts::Entity)
            .register(trusted_issuer::Entity)
            .register(entry::Entity)
            .register(revocation::Entity)
            .register(assertion::Entity)
            .register(record::Entity)
            .register(link::Entity)
            .register(blob::Entity)
            .register(blob_ref::Entity)
            .register(body::Entity)
            .register(segment::Entity)
            .register(garbage::Entity)
            .register(usage::entry::Entity)
            .register(usage::link::Entity)
            .register(crate::identity::entity::organization::Entity)
            .register(crate::identity::entity::member::Entity)
            .register(crate::identity::entity::key::Entity)
            .register(crate::identity::entity::binding::Entity)
            .register(crate::identity::entity::client_account::Entity)
            .register(crate::supply::entity::status::Entity)
            .register(crate::supply::entity::failure::Entity)
            .register(crate::supply::entity::reading::Entity)
            .register(crate::supply::entity::history::Entity)
            .register(crate::supply::entity::cycle::Entity)
            .register(crate::ledger::entity::unit::Entity)
            .register(crate::ledger::entity::claim::Entity)
            .register(crate::ledger::entity::entry::Entity)
            .register(crate::ledger::entity::quantity::Entity)
            .register(crate::ledger::entity::window::Entity)
            .register(crate::ledger::entity::movement::Entity)
            .register(crate::ledger::entity::group_set::Entity)
            .register(crate::ledger::entity::price_version::Entity)
            .sync(&tx)
            .await
            .map_err(database)?;
        // A document saved before the history existed has no known author or time.
        archive(&tx, "", "", 0).await?;
        tx.execute_unprepared(crate::identity::INDEXES)
            .await
            .map_err(database)?;
        tx.execute_unprepared(crate::ledger::INDEXES)
            .await
            .map_err(database)?;
        tx.execute_unprepared(
            "
          CREATE UNIQUE INDEX IF NOT EXISTS gpmux_users_username ON gpmux_users (username);
          CREATE INDEX IF NOT EXISTS gpmux_log_records_grant
            ON gpmux_log_records (grant_id, started_at_ms, id) WHERE grant_id IS NOT NULL;
          CREATE INDEX IF NOT EXISTS gpmux_usage_org
            ON gpmux_usage (organization_id, ended_at_ms, id) WHERE organization_id IS NOT NULL;
          CREATE INDEX IF NOT EXISTS gpmux_usage_grant
            ON gpmux_usage (grant_id, ended_at_ms, id) WHERE grant_id IS NOT NULL;
        ",
        )
        .await
        .map_err(database)?;
        // Entities cannot declare an index over several columns.
        for (name, owner) in [
            ("gpmux_log_records_time", None),
            ("gpmux_log_records_user", Some(record::Column::UserId)),
            ("gpmux_log_records_key", Some(record::Column::KeyId)),
            ("gpmux_log_records_model", Some(record::Column::Model)),
            (
                "gpmux_log_records_credential",
                Some(record::Column::CredentialId),
            ),
        ] {
            let mut index = Index::create();
            index.name(name).table(record::Entity).if_not_exists();
            for column in owner
                .into_iter()
                .chain([record::Column::StartedAtMs, record::Column::Id])
            {
                index.col(column);
            }
            tx.execute(&index).await.map_err(database)?;
        }
        use usage::entry::Column as Usage;
        for (name, owner) in [
            ("gpmux_usage_time", None),
            ("gpmux_usage_user", Some(Usage::UserId)),
            ("gpmux_usage_key", Some(Usage::KeyId)),
        ] {
            let mut index = Index::create();
            index.name(name).table(usage::entry::Entity).if_not_exists();
            for col in owner.into_iter().chain([Usage::EndedAtMs, Usage::Id]) {
                index.col(col);
            }
            tx.execute(&index).await.map_err(database)?;
        }
        tx.commit().await.map_err(database)
    }
}
