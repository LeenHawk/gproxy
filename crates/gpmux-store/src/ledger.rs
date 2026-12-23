//! Durable accounts: what callers owe, what upstream work costs, and the quota
//! windows both count towards.
//!
//! A [`Call`] is one logical request and carries the receivable. An [`Attempt`]
//! is one upstream dispatch and carries the cost. Both are billable units with
//! append-only entries. Amounts are integers in billionths of a currency unit
//! and are never added across currencies.
pub(crate) mod entity;
mod price;
mod quota;
mod report;
mod work;

pub use entity::{Basis, Effect, Outcome, Side, State};
pub use price::PriceVersion;
pub use quota::{Balance, Change, Drift, Enforcement, Limit, Measure, Period};
pub use report::{
    Amounts, Dimension, Entry, LedgerAccess, LedgerQuery, Movement, Posting, Stats, UnitDetail,
};
pub use work::{
    Adjustment, Admission, Attempt, Call, Charge, Groups, Quote, Receipt, Settlement, Unit,
};

pub(crate) const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_time
    ON gpmux_ledger_units (side, opened_at_ms, id);
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_user
    ON gpmux_ledger_units (user_id, opened_at_ms);
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_organization
    ON gpmux_ledger_units (organization_id, opened_at_ms) WHERE organization_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_key
    ON gpmux_ledger_units (key_id, opened_at_ms) WHERE key_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_grant
    ON gpmux_ledger_units (grant_id, opened_at_ms) WHERE grant_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_call
    ON gpmux_ledger_units (call_id);
CREATE INDEX IF NOT EXISTS gpmux_ledger_units_unfinished
    ON gpmux_ledger_units (touched_at_ms) WHERE state IN ('open', 'sent');
CREATE INDEX IF NOT EXISTS gpmux_ledger_claims_unit
    ON gpmux_ledger_claims (side, unit_id);
CREATE INDEX IF NOT EXISTS gpmux_ledger_entries_posted
    ON gpmux_ledger_entries (posted_at_ms);
CREATE INDEX IF NOT EXISTS gpmux_ledger_movements_window
    ON gpmux_ledger_movements (window_id, at_ms);";
