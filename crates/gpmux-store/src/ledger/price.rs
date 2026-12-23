use super::entity::price_version::{Column, Entity, Model};
use crate::{Error, Result, Store, database, insert_new};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Statement};
use serde::{Serialize, de::DeserializeOwned};

const IN_EFFECT: &str = "
SELECT * FROM gpmux_price_versions p
WHERE NOT EXISTS (
    SELECT 1 FROM gpmux_price_versions n
    WHERE n.book_id = p.book_id AND n.version = p.version + 1 AND n.effective_from_ms <= $1)
ORDER BY book_id, version";

/// Immutable. It is in effect until the next version of the same book starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PriceVersion<T> {
    pub book_id: String,
    pub version: i64,
    pub effective_from_ms: i64,
    pub author: String,
    pub created_at_ms: i64,
    pub prices: T,
}

fn decode<T: DeserializeOwned>(rows: Vec<Model>) -> Result<Vec<PriceVersion<T>>> {
    rows.into_iter()
        .map(|row| {
            Ok(PriceVersion {
                prices: serde_json::from_str(&row.data)?,
                book_id: row.book_id,
                version: row.version,
                effective_from_ms: row.effective_from_ms,
                author: row.author,
                created_at_ms: row.created_at_ms,
            })
        })
        .collect()
}

impl Store {
    /// Append the version after `expected_version`, which is 0 for a new book,
    /// and return its number. It has to start later than the version before.
    pub async fn publish_prices<T: Serialize>(
        &self,
        book_id: &str,
        expected_version: i64,
        effective_from_ms: i64,
        prices: &T,
        author: &str,
        now_ms: i64,
    ) -> Result<i64> {
        let latest: Option<(i64, i64)> = Entity::find()
            .select_only()
            .columns([Column::Version, Column::EffectiveFromMs])
            .filter(Column::BookId.eq(book_id))
            .order_by_desc(Column::Version)
            .into_tuple()
            .one(&self.db)
            .await
            .map_err(database)?;
        if latest.map_or(0, |(version, _)| version) != expected_version
            || latest.is_some_and(|(_, starts)| starts >= effective_from_ms)
        {
            return Err(Error::Conflict);
        }
        let version = expected_version + 1;
        let row = Model {
            book_id: book_id.to_owned(),
            version,
            effective_from_ms,
            author: author.to_owned(),
            created_at_ms: now_ms,
            data: serde_json::to_string(prices)?,
        };
        // A concurrent publisher takes the same number.
        insert_new(&self.db, row)
            .await?
            .then_some(version)
            .ok_or(Error::Conflict)
    }

    /// One version, to calculate an old amount again.
    pub async fn price_version<T: DeserializeOwned>(
        &self,
        book_id: &str,
        version: i64,
    ) -> Result<Option<PriceVersion<T>>> {
        let row = Entity::find_by_id((book_id.to_owned(), version))
            .one(&self.db)
            .await
            .map_err(database)?;
        Ok(decode(row.into_iter().collect())?.pop())
    }

    /// All versions of a book, oldest first.
    pub async fn price_history<T: DeserializeOwned>(
        &self,
        book_id: &str,
    ) -> Result<Vec<PriceVersion<T>>> {
        let rows = Entity::find()
            .filter(Column::BookId.eq(book_id))
            .order_by_asc(Column::Version)
            .all(&self.db)
            .await
            .map_err(database)?;
        decode(rows)
    }

    /// The version of every book in effect at `at_ms` and those that start
    /// later, ordered by book and version.
    pub async fn prices_from<T: DeserializeOwned>(
        &self,
        at_ms: i64,
    ) -> Result<Vec<PriceVersion<T>>> {
        let sql = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            IN_EFFECT,
            [at_ms.into()],
        );
        let rows = Entity::find()
            .from_raw_sql(sql)
            .all(&self.db)
            .await
            .map_err(database)?;
        decode(rows)
    }
}
