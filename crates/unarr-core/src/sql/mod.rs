//! Shared store interface. Each database worker owns exactly one connection.
//! SQLite keeps its native statement cache and update hooks. The PostgreSQL
//! variant issues prepared statements directly on the server.
#[cfg(feature = "postgres")]
mod dialect;
mod params;
#[cfg(feature = "postgres")]
mod pg;
#[cfg(feature = "postgres")]
mod schema;

use std::ops::Deref;

pub use params::{params_from_iter, Params};
#[cfg(feature = "postgres")]
use pg::pg_error;
use rusqlite::types::FromSql;
pub use rusqlite::{named_params, params, OptionalExtension};
use rusqlite::{Error, Result};

/// A row violated a constraint. Other failures must abort the import.
pub fn is_constraint(error: &Error) -> bool {
    match error {
        Error::SqliteFailure(e, _) => e.code == rusqlite::ErrorCode::ConstraintViolation,
        #[cfg(feature = "postgres")]
        Error::ToSqlConversionFailure(e) => e
            .downcast_ref::<pg::PgError>()
            .is_some_and(|e| e.code.starts_with("23")),
        _ => false,
    }
}

pub enum Connection {
    Sqlite(rusqlite::Connection),
    #[cfg(feature = "postgres")]
    Postgres(Box<pg::Session>),
}

impl Connection {
    pub fn open_in_memory() -> Result<Self> {
        rusqlite::Connection::open_in_memory().map(Self::Sqlite)
    }

    #[cfg(feature = "postgres")]
    pub(crate) fn postgres(dsn: &str, personality: crate::Personality) -> anyhow::Result<(Self, String)> {
        let (session, version) = pg::Session::open(dsn, personality)?;
        Ok((Self::Postgres(Box::new(session)), version))
    }

    pub fn is_postgres(&self) -> bool {
        !matches!(self, Self::Sqlite(_))
    }

    pub fn as_sqlite_mut(&mut self) -> Option<&mut rusqlite::Connection> {
        match self {
            Self::Sqlite(db) => Some(db),
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => None,
        }
    }

    pub(crate) fn take_changed(&self) -> bool {
        match self {
            Self::Sqlite(_) => false,
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => pg.changed.replace(false),
        }
    }

    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        match self {
            Self::Sqlite(c) => Ok(Statement::Sqlite(c.prepare(sql)?)),
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => Ok(Statement::Postgres(pg.prepare(sql)?)),
        }
    }

    pub fn prepare_cached(&self, sql: &str) -> Result<Statement<'_>> {
        match self {
            Self::Sqlite(c) => Ok(Statement::Cached(c.prepare_cached(sql)?)),
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => Ok(Statement::Postgres(pg.prepare(sql)?)),
        }
    }

    pub fn execute(&self, sql: &str, args: impl Params) -> Result<usize> {
        self.prepare(sql)?.execute(args)
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match self {
            Self::Sqlite(c) => c.execute_batch(sql),
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => pg.batch(sql),
        }
    }

    pub fn query_row<T>(
        &self,
        sql: &str,
        args: impl Params,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> Result<T> {
        self.prepare(sql)?.query_row(args, read)
    }

    pub fn is_autocommit(&self) -> bool {
        match self {
            Self::Sqlite(c) => c.is_autocommit(),
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => !pg.in_transaction.get(),
        }
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.unchecked_transaction()
    }

    pub fn unchecked_transaction(&self) -> Result<Transaction<'_>> {
        match self {
            Self::Sqlite(c) => c.execute_batch("BEGIN IMMEDIATE")?,
            #[cfg(feature = "postgres")]
            Self::Postgres(pg) => pg.batch("BEGIN")?,
        }
        Ok(Transaction {
            conn: self,
            done: false,
        })
    }
}

/// Store calls made via a transaction borrow the same dedicated session.
/// Unwinding, dropping or failing to commit rolls the transaction back.
pub struct Transaction<'a> {
    conn: &'a Connection,
    done: bool,
}

impl Deref for Transaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

pub enum Statement<'a> {
    Sqlite(rusqlite::Statement<'a>),
    Cached(rusqlite::CachedStatement<'a>),
    #[cfg(feature = "postgres")]
    Postgres(pg::Prepared<'a>),
}

impl Statement<'_> {
    pub fn column_index(&self, name: &str) -> Result<usize> {
        match self {
            Self::Sqlite(stmt) => stmt.column_index(name),
            Self::Cached(stmt) => stmt.column_index(name),
            #[cfg(feature = "postgres")]
            Self::Postgres(stmt) => stmt.column_index(name),
        }
    }

    pub fn execute(&mut self, args: impl Params) -> Result<usize> {
        match self {
            Self::Sqlite(stmt) => stmt.execute(args.sqlite()),
            Self::Cached(stmt) => stmt.execute(args.sqlite()),
            #[cfg(feature = "postgres")]
            Self::Postgres(stmt) => stmt.execute(args),
        }
    }

    pub fn query(&mut self, args: impl Params) -> Result<Rows<'_>> {
        match self {
            Self::Sqlite(stmt) => Ok(Rows::Sqlite(stmt.query(args.sqlite())?)),
            Self::Cached(stmt) => Ok(Rows::Sqlite(stmt.query(args.sqlite())?)),
            #[cfg(feature = "postgres")]
            Self::Postgres(stmt) => Ok(Rows::Postgres(stmt.query(args)?.into_iter())),
        }
    }

    pub fn query_row<T>(&mut self, args: impl Params, read: impl FnOnce(&Row<'_>) -> Result<T>) -> Result<T> {
        let mut rows = self.query(args)?;
        let row = rows.next()?.ok_or(Error::QueryReturnedNoRows)?;
        read(&row)
    }

    pub fn query_map<'a, T, F>(
        &'a mut self,
        args: impl Params,
        read: F,
    ) -> Result<impl Iterator<Item = Result<T>> + 'a>
    where
        F: FnMut(&Row<'_>) -> Result<T> + 'a,
    {
        self.query_and_then(args, read)
    }

    pub fn query_and_then<'a, T, E, F>(
        &'a mut self,
        args: impl Params,
        mut read: F,
    ) -> Result<impl Iterator<Item = std::result::Result<T, E>> + 'a>
    where
        F: FnMut(&Row<'_>) -> std::result::Result<T, E> + 'a,
        E: From<Error>,
    {
        let mut rows = self.query(args)?;
        Ok(std::iter::from_fn(move || {
            rows.next().transpose().map(|r| read(&r?))
        }))
    }
}

pub enum Rows<'a> {
    Sqlite(rusqlite::Rows<'a>),
    #[cfg(feature = "postgres")]
    Postgres(std::vec::IntoIter<postgres::Row>),
}

impl Rows<'_> {
    // SQLite lends each row until the next step, so this cannot be Iterator.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Row<'_>>> {
        match self {
            Self::Sqlite(rows) => Ok(rows.next()?.map(Row::Sqlite)),
            #[cfg(feature = "postgres")]
            Self::Postgres(rows) => Ok(rows.next().map(Row::Postgres)),
        }
    }
}

pub enum Row<'a> {
    Sqlite(&'a rusqlite::Row<'a>),
    #[cfg(feature = "postgres")]
    Postgres(postgres::Row),
}

pub trait Index: rusqlite::RowIndex {
    #[cfg(feature = "postgres")]
    fn position(&self, columns: &[postgres::Column]) -> Result<usize>;
}

impl Index for usize {
    #[cfg(feature = "postgres")]
    fn position(&self, columns: &[postgres::Column]) -> Result<usize> {
        if *self < columns.len() {
            Ok(*self)
        } else {
            Err(Error::InvalidColumnIndex(*self))
        }
    }
}

impl Index for &str {
    #[cfg(feature = "postgres")]
    fn position(&self, columns: &[postgres::Column]) -> Result<usize> {
        columns
            .iter()
            .position(|col| col.name().eq_ignore_ascii_case(self))
            .ok_or_else(|| Error::InvalidColumnName(self.to_string()))
    }
}

impl Row<'_> {
    pub fn get<I: Index, T: FromSql>(&self, index: I) -> Result<T> {
        match self {
            Self::Sqlite(row) => row.get(index),
            #[cfg(feature = "postgres")]
            Self::Postgres(row) => pg::read(row, index.position(row.columns())?),
        }
    }
}
