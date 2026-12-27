use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize)]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerState"))]
pub enum State {
    /// Registered. It is not known whether anything was sent.
    Open,
    /// Sent, or settled only in part.
    Sent,
    Settled,
    /// Needs review.
    Unknown,
    /// Known to have never been sent.
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize)]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerOutcome"))]
pub enum Outcome {
    Succeeded,
    Partial,
    Failed,
    Cancelled,
}

/// Where an amount comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize)]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "AmountBasis"))]
pub enum Basis {
    /// Calculated from measured quantities and a price.
    Contract,
    /// Values the use of a subscription.
    Estimated,
    /// Explicitly free, as opposed to unpriced.
    Free,
}

macro_rules! no_relations {
    () => {
        #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
        pub enum Relation {}

        impl ActiveModelBehavior for ActiveModel {}
    };
}

macro_rules! belongs_to_unit {
    () => {
        #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
        pub enum Relation {
            #[sea_orm(
                belongs_to = "super::unit::Entity",
                from = "Column::UnitId",
                to = "super::unit::Column::Id",
                on_delete = "Cascade"
            )]
            Unit,
        }

        impl ActiveModelBehavior for ActiveModel {}
    };
}

pub mod unit {
    use super::{Basis, Outcome, State};
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_ledger_units")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub call_id: Option<String>,
        /// The upstream WebSocket that carried it.
        pub connection_id: Option<String>,
        pub user_id: Option<String>,
        pub organization_id: Option<String>,
        pub grant_id: Option<String>,
        pub client_id: Option<String>,
        pub key_id: Option<String>,
        pub provider: String,
        pub credential_id: String,
        pub account_id: Option<String>,
        pub product: Option<String>,
        pub model: Option<String>,
        pub operation: String,
        pub purpose: String,
        pub price_rule: Option<String>,
        pub opened_at_ms: i64,
        pub data: String,

        pub state: State,
        pub outcome: Option<Outcome>,
        pub note: Option<String>,
        pub finished_at_ms: Option<i64>,
        pub touched_at_ms: i64,
        pub currency: Option<String>,
        pub nanos: i64,
        pub basis: Option<Basis>,
        /// JSON by metric.
        pub quantities: String,
        /// The other observations as JSON. Absent until there are any.
        pub usage: Option<String>,
        pub evidence_complete: bool,
        pub evidence_version: Option<i64>,
        pub revision: i64,
    }

    no_relations!();
}

/// An external identity, such as a video job.
pub mod claim {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_ledger_claims")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub key: String,
        pub unit_id: String,
    }

    belongs_to_unit!();
}

pub mod window {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_ledger_windows")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        #[sea_orm(unique_key = "generation")]
        pub rule_id: String,
        #[sea_orm(unique_key = "generation")]
        pub subject: String,
        #[sea_orm(unique_key = "generation")]
        pub generation: i64,
        pub measure: String,
        pub cycle: Option<i64>,
        pub length_ms: Option<i64>,
        pub starts_at_ms: i64,
        pub ends_at_ms: Option<i64>,
        /// A snapshot for rolling windows, which are summed from movements.
        pub used: i64,
        /// Units of unknown cost.
        pub pending: i64,
    }

    no_relations!();
}

/// Revision 0 binds a unit to a window.
pub mod movement {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_ledger_movements")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub unit_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub window_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub revision: i64,
        pub used: i64,
        pub pending: i64,
        /// When the unit was opened, also for later corrections.
        pub at_ms: i64,
    }

    belongs_to_unit!();
}
