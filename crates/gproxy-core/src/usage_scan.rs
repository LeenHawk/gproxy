//! Key-paged reads of structured usage records, independent of logs.

use gproxy_seaorm::{BatchConnectionTrait, BatchQuery, D1Type, FixedDecimal, Projection};
use gproxy_store::{Store, StoreError, entity::usage::usage_record};
use rust_decimal::Decimal;
use sea_orm::{
    ColumnTrait, Condition, DbBackend, DbErr, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait,
};

/// Maximum row budget for explicitly bounded reads, including credential spend.
/// Unbounded usage aggregates do not apply this limit.
pub const MAX_SCAN_ROWS: u64 = 50_000;

/// How many rows one round trip reads. Small enough that a scan never holds a
/// whole range at once.
pub const SCAN_CHUNK: u64 = 1_000;

/// The order a scan visits rows in. Both tie-break on `request_id`
/// ascending, which is unique, so a key cursor never repeats or skips a row
/// that shares a millisecond with the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanOrder {
    /// `(started_at_ms ASC, request_id ASC)`, for folds over a range.
    Oldest,
    /// `(started_at_ms DESC, request_id ASC)`, the order a record list is
    /// read in.
    Newest,
}

/// How far one scan got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanOutcome {
    /// Rows visited, whether or not the caller's fold kept them.
    pub scanned: u64,
    /// The cap stopped the scan with matching rows still unread.
    pub truncated: bool,
}

/// Read every row `condition` matches in `order`, handing each to `visit`,
/// and optionally stop after `cap` rows. Without a cap, read the full range.
///
/// Paging is by key, not by offset: an offset would re-read everything it
/// skipped on every chunk, and would repeat or drop rows if a request settled
/// while the scan ran.
async fn scan_inner<C: BatchConnectionTrait>(
    store: &Store<C>,
    condition: Condition,
    order: ScanOrder,
    cap: Option<u64>,
    mut visit: impl FnMut(&UsageRecord),
) -> Result<ScanOutcome, StoreError> {
    use usage_record::Column as Col;
    let repository = store.usage_records();
    let mut cursor: Option<(i64, String)> = None;
    let mut budget = cap.map(|cap| cap.max(1));
    let mut outcome = ScanOutcome::default();
    'chunks: loop {
        // One row past the budget, so the last chunk can tell "that was
        // everything" from "there is more and the cap stopped us".
        let limit = budget.map_or(SCAN_CHUNK, |left| SCAN_CHUNK.min(left.saturating_add(1)));
        let mut select = usage_record::Entity::find().filter(condition.clone());
        if let Some((started_at_ms, request_id)) = &cursor {
            select = select.filter(past(order, *started_at_ms, request_id));
        }
        select = match order {
            ScanOrder::Oldest => select.order_by_asc(Col::StartedAtMs),
            ScanOrder::Newest => select.order_by_desc(Col::StartedAtMs),
        };
        let rows = repository
            .query(select.order_by_asc(Col::RequestId).limit(limit))
            .await?;
        let fetched = rows.len() as u64;
        for row in &rows {
            if budget == Some(0) {
                outcome.truncated = true;
                break 'chunks;
            }
            cursor = Some((row.started_at_ms, row.request_id.clone()));
            visit(row);
            if let Some(left) = &mut budget {
                *left -= 1;
            }
            outcome.scanned += 1;
        }
        if fetched < limit {
            break;
        }
    }
    Ok(outcome)
}

/// Rows strictly after `(started_at_ms, request_id)` in `order`.
fn past(order: ScanOrder, started_at_ms: i64, request_id: &str) -> Condition {
    use usage_record::Column as Col;
    // Give SQLite a range it can seek on the by_user index. With the
    // timestamp behind an OR and separate bind parameters it may instead
    // revisit every earlier page. Ties advance by request ID in both orders.
    let range = match order {
        ScanOrder::Oldest => Col::StartedAtMs.gte(started_at_ms),
        ScanOrder::Newest => Col::StartedAtMs.lte(started_at_ms),
    };
    Condition::all().add(range).add(
        Condition::any()
            .add(Col::StartedAtMs.ne(started_at_ms))
            .add(Col::RequestId.gt(request_id)),
    )
}

/// The rows every usage read starts from: operations that produce usage, and
/// `started_at_ms` in the half-open `[from_ms, to_ms)`, so two adjacent ranges
/// cover every record exactly once.
pub fn usage_condition(from_ms: Option<i64>, to_ms: Option<i64>) -> Condition {
    use usage_record::Column as Col;
    let mut condition =
        Condition::all().add(Col::Operation.is_in(
            gproxy_protocol::Operation::usage_operations().map(gproxy_protocol::Operation::id),
        ));
    if let Some(from_ms) = from_ms {
        condition = condition.add(Col::StartedAtMs.gte(from_ms));
    }
    if let Some(to_ms) = to_ms {
        condition = condition.add(Col::StartedAtMs.lt(to_ms));
    }
    condition
}

/// One physical upstream usage row.
pub type UsageRecord = usage_record::Model;

pub async fn scan<C: BatchConnectionTrait>(
    store: &Store<C>,
    condition: Condition,
    order: ScanOrder,
    cap: Option<u64>,
    visit: impl FnMut(&UsageRecord),
) -> Result<ScanOutcome, StoreError> {
    scan_inner(store, condition, order, cap, visit).await
}

/// Lifetime totals of one user. `cost` is `None` when no record was priced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: Option<Decimal>,
}

/// Summed by the database: a user's history has no bound, and reading it row
/// by row would hold the single SQLite connection for every page.
pub async fn user_totals<C: BatchConnectionTrait>(
    store: &Store<C>,
    user_id: &str,
) -> Result<UserTotals, StoreError> {
    use sea_orm::sea_query::{Alias, ExprTrait};
    use usage_record::Column as Col;
    let db = store.connection();
    let backend = db.get_database_backend();
    // Text on the wire: a sum is an integer, a numeric or a decimal depending
    // on the backend, and must not pass through a float.
    let text = if backend == DbBackend::MySql {
        "CHAR"
    } else {
        "TEXT"
    };
    let mut select = usage_record::Entity::find()
        .select_only()
        .filter(usage_condition(None, None).add(Col::UserId.eq(user_id)));
    let mut projection = Projection::new();
    for (column, name) in [
        (Col::InputTokens, "input_tokens"),
        (Col::OutputTokens, "output_tokens"),
        (Col::Cost, "cost"),
    ] {
        select = select.expr_as(column.sum().cast_as(Alias::new(text)), name);
        projection = projection.column(name, D1Type::Text, true)?;
    }
    let rows = db
        .query_rows(BatchQuery::new(select.build(backend), projection))
        .await?;
    let Some(row) = rows.first() else {
        return Ok(UserTotals::default());
    };
    let sum = |name: &str| -> Result<Option<i128>, DbErr> {
        row.try_get::<Option<String>>("", name)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|error| DbErr::Type(format!("{name} sum: {error}")))
            })
            .transpose()
    };
    let tokens = |value: Option<i128>| value.unwrap_or(0).clamp(0, i128::from(u64::MAX)) as u64;
    Ok(UserTotals {
        input_tokens: tokens(sum("input_tokens")?),
        output_tokens: tokens(sum("output_tokens")?),
        cost: sum("cost")?
            .map(|atoms| Decimal::try_from_i128_with_scale(atoms, FixedDecimal::SCALE))
            .transpose()
            .map_err(|error| DbErr::Type(format!("cost sum: {error}")))?,
    })
}

/// USD spent by this credential's own calls. Filtering occurs in SQL before
/// the bounded scan, so unrelated traffic cannot consume the scan budget.
pub async fn credential_usd_cost<C: BatchConnectionTrait>(
    store: &Store<C>,
    credential_id: &str,
    from_ms: i64,
    to_ms: i64,
    models: impl Fn(Option<&str>) -> bool,
    max_rows: u64,
) -> Result<(Decimal, bool), StoreError> {
    use usage_record::Column as Col;
    let mut total = Decimal::ZERO;
    let outcome = scan_inner(
        store,
        usage_condition(Some(from_ms), Some(to_ms)).add(Col::CredentialId.eq(credential_id)),
        ScanOrder::Oldest,
        Some(max_rows.clamp(1, MAX_SCAN_ROWS)),
        |row| {
            if models((!row.model.is_empty()).then_some(row.model.as_str()))
                && let Some(cost) = row.cost
            {
                total += cost.decimal();
            }
        },
    )
    .await?;
    Ok((total, outcome.truncated))
}
