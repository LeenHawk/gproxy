//! What is known about the upstream models of each provider. The list of the
//! vendor and the operator write separate columns, and the operator wins.
use crate::{Result, Store, database, entity::model_facts as row};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, sea_query::OnConflict};
use serde::Serialize;
use serde_json::{Map, Value};

const BATCH: usize = 500;

pub type Facts = Map<String, Value>;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelFacts {
    pub provider: String,
    pub model: String,
    /// Read from the vendor's model list.
    #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
    pub vendor: Facts,
    /// Set by the operator.
    #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
    pub own: Facts,
}

impl ModelFacts {
    pub fn merged(&self) -> Facts {
        let mut facts = self.vendor.clone();
        facts.extend(self.own.clone());
        facts
    }
}

fn read(row: row::Model) -> Result<ModelFacts> {
    let facts = |text: Option<String>| -> Result<Facts> {
        Ok(text.map_or(Ok(Facts::new()), |text| serde_json::from_str(&text))?)
    };
    Ok(ModelFacts {
        provider: row.provider,
        model: row.model,
        vendor: facts(row.vendor)?,
        own: facts(row.own)?,
    })
}

impl Store {
    pub async fn model_facts(&self, providers: &[&str]) -> Result<Vec<ModelFacts>> {
        row::Entity::find()
            .filter(row::Column::Provider.is_in(providers.iter().copied()))
            .all(&self.db)
            .await
            .map_err(database)?
            .into_iter()
            .map(read)
            .collect()
    }

    pub async fn model_fact(&self, provider: &str, model: &str) -> Result<Option<ModelFacts>> {
        row::Entity::find_by_id((provider.to_owned(), model.to_owned()))
            .one(&self.db)
            .await
            .map_err(database)?
            .map(read)
            .transpose()
    }

    /// Replace what the operator set. Empty facts leave those of the vendor.
    pub async fn set_model_facts(&self, provider: &str, models: &[(String, Facts)]) -> Result<()> {
        self.write_facts(provider, models, row::Column::Own).await
    }

    /// Replace what the vendor lists for these models.
    pub async fn save_vendor_facts(
        &self,
        provider: &str,
        models: &[(String, Facts)],
    ) -> Result<()> {
        self.write_facts(provider, models, row::Column::Vendor)
            .await
    }

    async fn write_facts(
        &self,
        provider: &str,
        models: &[(String, Facts)],
        column: row::Column,
    ) -> Result<()> {
        use row::Column::{Model, Provider};
        for batch in models.chunks(BATCH) {
            let mut rows = Vec::with_capacity(batch.len());
            for (model, facts) in batch {
                let text = (!facts.is_empty())
                    .then(|| serde_json::to_string(facts))
                    .transpose()?;
                let mut row = row::ActiveModel {
                    provider: Set(provider.to_owned()),
                    model: Set(model.clone()),
                    vendor: Set(None),
                    own: Set(None),
                };
                match column {
                    row::Column::Vendor => row.vendor = Set(text),
                    _ => row.own = Set(text),
                }
                rows.push(row);
            }
            row::Entity::insert_many(rows)
                .on_conflict(
                    OnConflict::columns([Provider, Model])
                        .update_column(column)
                        .to_owned(),
                )
                .exec_without_returning(&self.db)
                .await
                .map_err(database)?;
        }
        Ok(())
    }
}
