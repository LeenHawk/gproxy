//! Durable accounts: what every upstream request costs, and the quota windows
//! it counts towards.
//!
//! An [`Attempt`] is one upstream dispatch. A retry is a new one with the same
//! `call_id`. Amounts are integers in billionths of a currency unit and are
//! never added across currencies.
pub(crate) mod entity;
mod quota;
mod report;
mod work;

pub use entity::{Basis, Outcome, State};
pub use quota::{Balance, Enforcement, Limit, Measure, Period};
pub use report::{Amounts, Dimension, LedgerAccess, LedgerQuery, Stats};
pub use work::{Admission, Attempt, Charge, Quote, Settlement, Unit};

pub(crate) const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_time
    ON gyrcora_ledger_units (opened_at_ms, id);
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_finished
    ON gyrcora_ledger_units (finished_at_ms, id) WHERE usage IS NOT NULL;
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_call
    ON gyrcora_ledger_units (call_id);
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_connection
    ON gyrcora_ledger_units (connection_id) WHERE connection_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_user
    ON gyrcora_ledger_units (user_id, opened_at_ms);
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_organization
    ON gyrcora_ledger_units (organization_id, opened_at_ms) WHERE organization_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_key
    ON gyrcora_ledger_units (key_id, opened_at_ms) WHERE key_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_grant
    ON gyrcora_ledger_units (grant_id, opened_at_ms) WHERE grant_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_credential
    ON gyrcora_ledger_units (credential_id, opened_at_ms);
CREATE INDEX IF NOT EXISTS gyrcora_ledger_units_unfinished
    ON gyrcora_ledger_units (touched_at_ms) WHERE state IN ('open', 'sent');
CREATE INDEX IF NOT EXISTS gyrcora_ledger_claims_unit
    ON gyrcora_ledger_claims (unit_id);
CREATE INDEX IF NOT EXISTS gyrcora_ledger_movements_window
    ON gyrcora_ledger_movements (window_id, at_ms);";
