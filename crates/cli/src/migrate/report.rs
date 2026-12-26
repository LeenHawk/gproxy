//! What was read, what was written and what an operator still has to look at.
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write};

#[derive(Default, Serialize)]
pub struct Table {
    pub rows: u64,
    pub migrated: u64,
    /// Rows left behind, by reason.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub skipped: BTreeMap<String, u64>,
}

/// Amounts are nanos of USD, the unit of both versions.
#[derive(Default, Serialize)]
pub struct Billing {
    pub usage_records: i64,
    pub unknown_cost_records: i64,
    pub source_nanos: i64,
    pub imported_nanos: i64,
    pub carried_quota_windows: u64,
    pub carried_quota_nanos: i64,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub dry_run: bool,
    pub source: &'static str,
    /// What this kind of source never contains.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub not_in_source: &'static [&'static str],
    pub tables: BTreeMap<String, Table>,
    pub billing: Billing,
    /// v5 has no names for users. ID to v4 name.
    pub users: BTreeMap<String, String>,
    pub organizations: BTreeMap<String, String>,
    pub providers: BTreeMap<String, String>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub public_url: Option<String>,
}

impl Report {
    pub fn migrated(&mut self, table: &str) {
        self.table(table).migrated += 1;
    }

    pub fn skipped(&mut self, table: &str, reason: &str) {
        *self
            .table(table)
            .skipped
            .entry(reason.to_owned())
            .or_default() += 1;
    }

    pub fn table(&mut self, name: &str) -> &mut Table {
        self.tables.entry(name.to_owned()).or_default()
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.warnings.push(text.into());
    }

    /// Every source row is either migrated or skipped for a reason.
    pub fn unaccounted(&self) -> Vec<&str> {
        let short = |table: &Table| table.migrated + table.skipped.values().sum::<u64>();
        self.tables
            .iter()
            .filter(|(_, table)| short(table) != table.rows)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn summary(&self) -> String {
        let mut text = String::new();
        for (name, table) in self.tables.iter().filter(|(_, table)| table.rows > 0) {
            let skipped: u64 = table.skipped.values().sum();
            let _ = writeln!(
                text,
                "{name:<28} {:>9} read {:>9} migrated {skipped:>9} skipped",
                table.rows, table.migrated
            );
        }
        if self.not_in_source.is_empty() {
            let _ = writeln!(
                text,
                "usage cost: {} nanoUSD in the source, {} in the new ledger",
                self.billing.source_nanos, self.billing.imported_nanos
            );
        } else {
            let _ = writeln!(text, "a {} does not contain:", self.source);
            for missing in self.not_in_source {
                let _ = writeln!(text, "- {missing}");
            }
        }
        let _ = writeln!(text, "warnings: {}", self.warnings.len());
        text
    }
}
