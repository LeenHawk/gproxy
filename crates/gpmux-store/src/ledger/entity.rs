use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

/// Which account a unit belongs to.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize,
)]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "LedgerSide"))]
pub enum Side {
    /// Owed by the caller.
    #[default]
    Sale,
    /// Consumed upstream.
    Cost,
}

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
    /// Needs review. Its reservations stay in place.
    Unknown,
    /// Known to have never been sent.
    Released,
    /// Refused before any dispatch.
    Rejected,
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
    /// Reported by the supplier.
    Confirmed,
    /// Calculated from measured quantities and a price version.
    Contract,
    Estimated,
    /// Explicitly free, as opposed to unpriced.
    Free,
}

/// What an entry did to its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize)]
#[sea_orm(rs_type = "String", db_type = "Text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Applied,
    /// Older than, or equal to, the evidence already applied.
    Ignored,
    /// Contradicts evidence of the same version. The unit needs review.
    Disputed,
    Adjusted,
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
                from = "(Column::Side, Column::UnitId)",
                to = "(super::unit::Column::Side, super::unit::Column::Id)",
                on_delete = "Cascade"
            )]
            Unit,
        }

        impl ActiveModelBehavior for ActiveModel {}
    };
}

pub mod unit {
    use super::{Basis, Outcome, Side, State};
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_units")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub side: Side,
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub call_id: Option<String>,
        pub user_id: Option<String>,
        pub organization_id: Option<String>,
        pub grant_id: Option<String>,
        pub client_id: Option<String>,
        pub key_id: Option<String>,
        /// Quoted for a sale, actual for a cost. The same goes for `model`.
        pub provider: Option<String>,
        pub credential_id: Option<String>,
        pub account_id: Option<String>,
        pub model: Option<String>,
        pub operation: String,
        pub purpose: Option<String>,
        pub price_rule: Option<String>,
        pub user_groups: Option<String>,
        pub provider_groups: Option<String>,
        pub model_groups: Option<String>,
        pub opened_at_ms: i64,
        pub data: String,

        pub state: State,
        pub outcome: Option<Outcome>,
        pub note: Option<String>,
        pub finished_at_ms: Option<i64>,
        pub touched_at_ms: i64,
        pub currency: Option<String>,
        pub settled_nanos: i64,
        pub adjusted_nanos: i64,
        pub basis: Option<Basis>,
        pub measured: bool,
        pub evidence_complete: bool,
        pub evidence_version: Option<i64>,
        pub revision: i64,
    }

    no_relations!();
}

/// An external identity, such as a video job or an idempotency key.
pub mod claim {
    use super::Side;
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_claims")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub side: Side,
        #[sea_orm(primary_key, auto_increment = false)]
        pub key: String,
        pub unit_id: String,
    }

    belongs_to_unit!();
}

pub mod entry {
    use super::{Basis, Effect, Side};
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_entries")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, unique_key = "observation")]
        pub side: Side,
        #[sea_orm(primary_key, auto_increment = false, unique_key = "observation")]
        pub unit_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub revision: i64,
        #[sea_orm(unique_key = "observation")]
        pub observation_id: String,
        pub effect: Effect,
        pub currency: Option<String>,
        pub nanos: i64,
        pub basis: Option<Basis>,
        pub posted_at_ms: i64,
        pub data: String,
    }

    belongs_to_unit!();
}

/// The current reading of a unit.
pub mod quantity {
    use super::Side;
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_quantities")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub side: Side,
        #[sea_orm(primary_key, auto_increment = false)]
        pub unit_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub metric: String,
        pub quantity: i64,
    }

    belongs_to_unit!();
}

pub mod window {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_windows")]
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
        pub closed: bool,
        /// A snapshot for rolling windows, which are summed from movements.
        pub used: i64,
        pub held: i64,
        pub pending: i64,
    }

    no_relations!();
}

/// Revision 0 binds a unit to a window and holds its reservation.
pub mod movement {
    use super::Side;
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_movements")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub side: Side,
        #[sea_orm(primary_key, auto_increment = false)]
        pub unit_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub window_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub revision: i64,
        pub used: i64,
        pub held: i64,
        pub pending: i64,
        pub used_after: i64,
        /// When the unit was opened, also for later corrections.
        pub at_ms: i64,
    }

    belongs_to_unit!();
}

/// Immutable sets of group IDs, addressed by their content.
pub mod group_set {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_ledger_group_sets")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub set_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        #[sea_orm(indexed)]
        pub group_id: String,
    }

    no_relations!();
}

pub mod price_version {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gpmux_price_versions")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub book_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub version: i64,
        pub effective_from_ms: i64,
        pub author: String,
        pub created_at_ms: i64,
        pub data: String,
    }

    no_relations!();
}
