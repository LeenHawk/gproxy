//! Usage history, its charges and the running budget windows.
//!
//! v4 had one amount per request. It was both what the caller was charged and
//! what the call cost, so it is posted on both sides of the new ledger.
use super::{
    accounts::Accounts,
    document::{self, Data},
    prices,
    report::Report,
    source::{ATOMS, CredentialCycle, QuotaWindow, Source, Totals, Usage},
};
use crate::{Result, bootstrap::ADMIN, context};
use gpmux::{
    billing::{Access, Identity, quota::Subject},
    metering::{Completeness, Metric, RequestFacts, Usage as Metered},
    observability::{self, Timing},
    store::{
        Store, UsageRecord,
        ledger::{
            Adjustment, Admission, Attempt, Basis, Call, Charge, Enforcement, Limit, Measure,
            Outcome, Period, Settlement, Side,
        },
        supply::{ImportedCycle, Models},
    },
};
use sea_orm::{DatabaseConnection, DbBackend, FromQueryResult, Statement};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

const UNKNOWN: &str = "v4:unknown";

fn charge(nanos: Option<i64>) -> Option<Charge> {
    nanos.map(|nanos| Charge::Amount {
        currency: "USD".into(),
        nanos,
        basis: Basis::Contract,
    })
}

/// None for what v4 did not report. Fixed-point counts are rounded down, the
/// original stays in the evidence.
fn quantities(row: &Usage) -> BTreeMap<Metric, u64> {
    let mut found = BTreeMap::new();
    let tokens = [
        ("input_tokens", row.input_tokens),
        ("output_tokens", row.output_tokens),
        ("cached_input_tokens", row.cached_input_tokens),
        ("reasoning_tokens", row.reasoning_tokens),
    ];
    let counts = [
        ("image_input_tokens", row.image_input_tokens),
        ("image_output_tokens", row.image_output_tokens),
        ("image_outputs", row.image_outputs),
        ("audio_input_tokens", row.audio_input_tokens),
        ("cached_audio_input_tokens", row.cached_audio_input_tokens),
        ("audio_output_tokens", row.audio_output_tokens),
        ("audio_seconds", row.audio_seconds),
        ("audio_characters", row.audio_characters),
        ("video_input_tokens", row.video_input_tokens),
        ("video_tokens", row.video_tokens),
        ("video_seconds", row.video_seconds),
        ("video_outputs", row.video_outputs),
        ("search_units", row.search_units),
        ("web_searches", row.web_searches),
        ("web_fetches", row.web_fetches),
        ("file_searches", row.file_searches),
        ("code_interpreter_sessions", row.code_interpreter_sessions),
        ("tool_calls", row.tool_calls),
        ("requests", row.requests),
    ];
    for (name, count) in tokens {
        if let Some(count) = count.and_then(|n| u64::try_from(n).ok()) {
            found.insert(prices::metric(name), count);
        }
    }
    for (name, atoms) in counts {
        if let Some(atoms) = atoms.and_then(|n| u64::try_from(n).ok()) {
            let count = u128::from(atoms) * u128::from(prices::scale(name)) / ATOMS as u128;
            found.insert(prices::metric(name), count as u64);
        }
    }
    let writes: Vec<Value> = row
        .cache_creation
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    for write in &writes {
        let tokens = write["tokens"].as_u64().unwrap_or(0);
        let retention = match write["ttl_seconds"].as_u64() {
            Some(300) => Some(Metric::CacheWrite5mTokens),
            Some(1800) => Some(Metric::CacheWrite30mTokens),
            Some(3600) => Some(Metric::CacheWrite1hTokens),
            Some(43200) => Some(Metric::CacheWrite12hTokens),
            _ => None,
        };
        for metric in [Some(Metric::CacheWriteTokens), retention]
            .into_iter()
            .flatten()
        {
            *found.entry(metric).or_default() += tokens;
        }
    }
    found
}

fn outcome(state: Option<&str>) -> Outcome {
    match state {
        Some("cancelled") => Outcome::Cancelled,
        Some("failed") => Outcome::Failed,
        Some("collecting") => Outcome::Partial,
        _ => Outcome::Succeeded,
    }
}

async fn import_one(store: &Store, row: Usage, organization: Option<&String>) -> Result<()> {
    let id = row.request_id.clone();
    let identity = row.user_id.clone().map(|user_id| Identity {
        user_id,
        organization_id: organization.cloned(),
        access: row.api_key_id.clone().map_or(Access::Session, Access::Key),
    });
    let started = row.started_at_ms;
    let ended = row
        .ended_at_ms
        .or_else(|| Some(started + row.duration_ms?))
        .unwrap_or(started);
    let operation = document::operation(&row.operation).to_owned();
    let provider = row.provider_id.clone().unwrap_or_else(|| UNKNOWN.into());
    let credential_id = row.credential_id.clone().unwrap_or_else(|| UNKNOWN.into());
    let model = Some(row.model.clone()).filter(|model| !model.is_empty());
    let quantities = quantities(&row);

    let call = identity.clone().map(|identity| Call {
        id: id.clone(),
        identity,
        product: model.clone(),
        operation: operation.clone(),
        provider: Some(provider.clone()),
        groups: Default::default(),
        quote: None,
        admitted_at_ms: started,
        claim: None,
        limits: Vec::new(),
        details: json!({"source": "gproxy-v4"}),
    });
    let attempt = Attempt {
        id: id.clone(),
        call_id: call.is_some().then(|| id.clone()),
        identity: identity.clone(),
        parent_id: None,
        purpose: "primary".into(),
        provider: provider.clone(),
        credential_id: credential_id.clone(),
        account_id: None,
        model: model.clone(),
        operation: operation.clone(),
        groups: Default::default(),
        quote: None,
        dispatched_at_ms: started,
        claim: None,
        limits: Vec::new(),
        details: json!({"source": "gproxy-v4", "record": row}),
    };
    let settlement = Settlement {
        observation_id: "v4-import".into(),
        version: 0,
        complete: true,
        outcome: outcome(row.state.as_deref()),
        finished_at_ms: ended,
        charge: charge(row.cost),
        quantities: quantities.clone(),
        components: json!({"source": "gproxy-v4"}),
    };
    let record = UsageRecord {
        exchanges: Vec::new(),
        id: id.clone(),
        upstream_id: row.attempt_id.clone().unwrap_or_else(|| id.clone()),
        downstream_ids: vec![id.clone()],
        identity: observability::Identity {
            user_id: row.user_id,
            key_id: identity
                .as_ref()
                .and_then(|i| i.key_id().map(str::to_owned)),
            organization_id: identity.and_then(|i| i.organization_id),
            grant_id: None,
        },
        provider,
        credential_id,
        operation,
        model: model.clone(),
        attempt: row.attempt_id.map(|id| observability::Attempt {
            id,
            ordinal: row
                .attempt_ordinal
                .and_then(|n| n.try_into().ok())
                .unwrap_or(0),
        }),
        started_at_ms: started,
        ended_at_ms: ended,
        timing: Timing {
            first_output_at_ms: row.ttft_ms.map(|ms| started + ms),
            ..Default::default()
        },
        unit: None,
        usage: Metered {
            reported: Default::default(),
            request: RequestFacts {
                model,
                ..Default::default()
            },
            response_model: row.response_model,
            actual_service_tier: row.actual_service_tier,
            actual_size: None,
            actual_quality: None,
            video_job_id: None,
            quantities,
            completeness: match row.completeness.as_deref() {
                Some("complete") => Completeness::Complete,
                Some("partial") => Completeness::Partial,
                _ => Completeness::Missing,
            },
        },
    };

    let failed = context("import usage");
    if store
        .admit(call.as_ref(), Some(&attempt))
        .await
        .map_err(failed)?
        != Admission::Opened
    {
        return Err(format!("usage record {id} was imported twice").into());
    }
    for side in [Side::Cost, Side::Sale] {
        if side == Side::Sale && call.is_none() {
            continue;
        }
        let usage = (side == Side::Cost).then_some(&record);
        store
            .settle(side, &id, &settlement, usage, ended)
            .await
            .map_err(context("settle imported usage"))?;
    }
    Ok(())
}

pub async fn import(
    source: &Source,
    store: &Store,
    accounts: &Accounts,
    report: &mut Report,
) -> Result<()> {
    // v4 did not record the organization. A key never changed it.
    let organizations: HashMap<_, _> = accounts
        .keys
        .iter()
        .filter_map(|key| Some((key.id.as_str(), accounts.organization(key)?)))
        .collect();
    let mut after = String::new();
    let mut done = 0;
    loop {
        let page = source.usage(&after).await?;
        let Some(last) = page.last() else {
            break;
        };
        after = last.request_id.clone();
        for row in page {
            let organization = row
                .api_key_id
                .as_deref()
                .and_then(|id| organizations.get(id));
            import_one(store, row, organization).await?;
            report.migrated("usage_records");
            done += 1;
        }
        if done % 10_000 == 0 {
            eprintln!("imported {done} usage records");
        }
    }
    Ok(())
}

/// Carry what is already spent in the present window of every budget.
///
/// The amount is settled to fill the window and taken back without touching it.
/// The ledger total stays that of the usage records.
/// The history of upstream allowances. What v4 spent in a period still open is
/// a fixed amount, and the ledger counts on from the import.
pub async fn cycles(
    source: &Source,
    store: &Store,
    data: &Data,
    now: i64,
    report: &mut Report,
) -> Result<()> {
    let rows: Vec<CredentialCycle> = source
        .all("SELECT * FROM credential_cycles ORDER BY id")
        .await?;
    let mut cycles = Vec::with_capacity(rows.len());
    for row in rows {
        let scope: Value = serde_json::from_str(&row.scope).unwrap_or_default();
        let names = |field: &str| -> Option<Vec<String>> {
            serde_json::from_value(scope.get(field)?.clone()).ok()
        };
        let models = if let Some(names) = names("models") {
            Models::Only(names)
        } else if let Some(prefixes) = names("model_prefixes") {
            Models::Families(prefixes)
        } else if scope == "all" {
            Models::All
        } else {
            report.skipped("credential_cycles", "unknown scope");
            continue;
        };
        let kept = data.credentials.iter().any(|c| c.id == row.credential_id);
        // Nothing will close the last period of a deleted credential.
        let closed_at_ms = row
            .closed_at_ms
            .or((!kept).then(|| row.ends_at_ms.unwrap_or(now).min(now)));
        cycles.push(ImportedCycle {
            counted_from_ms: closed_at_ms.unwrap_or(now),
            id: row.id,
            credential_id: row.credential_id,
            dimension: row.dimension_id.unwrap_or(row.window_id),
            models,
            starts_at_ms: row.starts_at_ms,
            ends_at_ms: row.ends_at_ms,
            closed_at_ms,
            opened_by: row.opened_by,
            estimated: row.boundary == "local",
            // From billionths of a percent to millionths of the whole.
            used: row.sample_used_percent.map(|used| used / 100_000),
            used_at_ms: row.sample_at_ms,
            cost_nanos: row.cost_usd,
        });
        report.migrated("credential_cycles");
    }
    store
        .import_cycles(cycles)
        .await
        .map_err(context("import allowance history"))
}

pub async fn windows(
    source: &Source,
    store: &Store,
    data: &Data,
    accounts: &Accounts,
    now: i64,
    report: &mut Report,
) -> Result<()> {
    let rows: Vec<QuotaWindow> = source
        .all("SELECT * FROM quota_windows ORDER BY starts_at_ms DESC, id")
        .await?;
    let mut carried = Vec::new();
    for window in rows {
        let quota = data
            .quotas
            .iter()
            .find(|q| q.id == window.quota_id && q.enabled);
        let open = window.starts_at_ms <= now && window.ends_at_ms.is_none_or(|end| end > now);
        let period = quota.and_then(document::period);
        let (Some(quota), Some(period), true) = (quota, period, open) else {
            report.skipped("quota_windows", "closed, or its quota is not in use");
            continue;
        };
        if carried.contains(&quota.id) {
            report.skipped("quota_windows", "replaced by a later window");
            continue;
        }
        let organization = match quota.owner_kind.trim() {
            "team" => accounts.teams.iter().find(|t| t.id == quota.owner_id),
            _ => None,
        }
        .map_or(quota.owner_id.as_str(), |team| &team.organization_id);
        let subject = match quota.owner_kind.trim() {
            "user" => Subject::User(&quota.owner_id),
            "api_key" => Subject::Key(&quota.owner_id),
            "team" | "org" => Subject::Organization(organization),
            _ => {
                report.skipped("quota_windows", "its quota is not migrated");
                continue;
            }
        };
        let cycle = period.cycle(now).ok_or("a quota period is out of range")?;
        if window.ends_at_ms.is_some() && window.ends_at_ms != cycle.ends_at_ms {
            report.warn(format!(
                "quota {}: its window was reset by hand. The amount used is kept, but it now \
                 ends with the regular period",
                quota.id
            ));
        }
        carried.push(quota.id.clone());
        report.migrated("quota_windows");
        if window.used <= 0 {
            continue;
        }

        let id = format!("v4-quota:{}", window.id);
        let limit = Limit {
            rule_id: document::quota_rule(&quota.id),
            subject: serde_json::to_string(&subject)?,
            measure: Measure::Money("USD".into()),
            period: Period::Cycle {
                cycle: cycle.id,
                ends_at_ms: cycle.ends_at_ms,
            },
            maximum: quota.limit_value,
            enforcement: Enforcement::Notify,
            amount: 0,
        };
        let call = Call {
            id: id.clone(),
            identity: Identity {
                user_id: ADMIN.into(),
                organization_id: None,
                access: Access::Session,
            },
            product: None,
            operation: "v4_quota_balance".into(),
            provider: None,
            groups: Default::default(),
            quote: None,
            admitted_at_ms: now,
            claim: None,
            limits: vec![limit],
            details: json!({"source": "gproxy-v4", "quota": quota.id, "window": window.id}),
        };
        let settlement = Settlement {
            observation_id: "v4-import".into(),
            version: 0,
            complete: true,
            outcome: Outcome::Succeeded,
            finished_at_ms: now,
            charge: charge(Some(window.used)),
            quantities: BTreeMap::new(),
            components: json!({"source": "gproxy-v4"}),
        };
        let correction = Adjustment {
            id: "v4-import-offset".into(),
            currency: "USD".into(),
            nanos: -window.used,
            affects_quota: false,
            author: "gpmux migrate".into(),
            reason: "already charged with the imported usage records".into(),
        };
        let failed = || context("import quota window");
        store.admit(Some(&call), None).await.map_err(failed())?;
        let settled = store.settle(Side::Sale, &id, &settlement, None, now).await;
        settled.map_err(failed())?;
        let adjusted = store.adjust(Side::Sale, &id, &correction, now).await;
        adjusted.map_err(failed())?;
        report.billing.carried_quota_windows += 1;
        report.billing.carried_quota_nanos += window.used;
    }
    Ok(())
}

#[derive(FromQueryResult)]
struct Imported {
    units: i64,
    nanos: i64,
}

/// Compare the new ledger with the source, record by record and nano by nano.
pub async fn reconcile(
    source: &Source,
    db: &DatabaseConnection,
    report: &mut Report,
) -> Result<()> {
    let expected: Totals = source
        .one(
            "SELECT COUNT(*) AS records, COUNT(*) - COUNT(cost) AS unknown, \
             COALESCE(SUM(cost), 0) AS nanos, \
             COALESCE(SUM(CASE WHEN user_id IS NOT NULL THEN cost END), 0) AS with_user \
             FROM usage_records",
        )
        .await?;
    let mut sides = Vec::new();
    for side in ["cost", "sale"] {
        let sql = "SELECT COUNT(*) AS units, \
                   COALESCE(SUM(settled_nanos + adjusted_nanos), 0) AS nanos \
                   FROM gpmux_ledger_units WHERE side = ?";
        let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, [side.into()]);
        let row = Imported::find_by_statement(statement).one(db).await;
        sides.push(
            row.map_err(context("read the new ledger"))?
                .ok_or("empty ledger")?,
        );
    }
    let billing = &mut report.billing;
    billing.usage_records = expected.records;
    billing.unknown_cost_records = expected.unknown;
    billing.source_nanos = expected.nanos;
    billing.source_with_user_nanos = expected.with_user;
    billing.cost_nanos = sides[0].nanos;
    billing.sale_nanos = sides[1].nanos;
    if sides[0].units != expected.records
        || sides[0].nanos != expected.nanos
        || sides[1].nanos != expected.with_user
    {
        return Err(format!(
            "the ledger does not match the source: {} records and {} nanos read, {} and {} \
             written, sales {} of {}",
            expected.records,
            expected.nanos,
            sides[0].units,
            sides[0].nanos,
            sides[1].nanos,
            expected.with_user
        )
        .into());
    }
    Ok(())
}
