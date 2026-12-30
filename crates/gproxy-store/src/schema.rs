use crate::{
    Result, Store, database,
    entity::{
        assertion, client, config, credential, entry, revocation, sealing_key, trusted_issuer, user,
    },
    logs::entity::{blob, blob_ref, body, garbage, link, record, segment},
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
            .register(credential::Entity)
            .register(crate::entity::channel_profile::Entity)
            .register(crate::entity::proxy_revision::Entity)
            .register(crate::entity::document::Entity)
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
            .register(crate::identity::entity::organization::Entity)
            .register(crate::identity::entity::member::Entity)
            .register(crate::identity::entity::key::Entity)
            .register(crate::identity::entity::binding::Entity)
            .register(crate::identity::entity::client_account::Entity)
            .register(crate::identity::entity::session::Entity)
            .register(crate::audit::entity::Entity)
            .register(crate::supply::entity::status::Entity)
            .register(crate::supply::entity::failure::Entity)
            .register(crate::supply::entity::reading::Entity)
            .register(crate::supply::entity::cycle::Entity)
            .register(crate::ledger::entity::unit::Entity)
            .register(crate::ledger::entity::claim::Entity)
            .register(crate::ledger::entity::window::Entity)
            .register(crate::ledger::entity::movement::Entity)
            .sync(&tx)
            .await
            .map_err(database)?;
        tx.execute_unprepared(crate::identity::INDEXES)
            .await
            .map_err(database)?;
        tx.execute_unprepared(crate::ledger::INDEXES)
            .await
            .map_err(database)?;
        tx.execute_unprepared(
            "
          CREATE INDEX IF NOT EXISTS gproxy_log_records_grant
            ON gproxy_log_records (grant_id, started_at_ms, id) WHERE grant_id IS NOT NULL;
        ",
        )
        .await
        .map_err(database)?;
        // Entities cannot declare an index over several columns.
        for (name, owner) in [
            ("gproxy_log_records_time", None),
            ("gproxy_log_records_user", Some(record::Column::UserId)),
            ("gproxy_log_records_key", Some(record::Column::KeyId)),
            ("gproxy_log_records_model", Some(record::Column::Model)),
            (
                "gproxy_log_records_credential",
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
        tx.commit().await.map_err(database)
    }
}
