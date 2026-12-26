//! A single native PostgreSQL session per personality. Statements carry
//! parameter values over the extended query protocol, never in SQL text.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use bytes::BytesMut;
use postgres::types::{Format, IsNull, ToSql, Type};
use postgres::Client;
use rusqlite::types::{FromSql, Value, ValueRef};
use rusqlite::{Error, Result};

use super::{dialect, schema, Index, Params};
use crate::Personality;

#[derive(Debug, thiserror::Error)]
#[error("PostgreSQL {code}{position}")]
pub(super) struct PgError {
    pub(super) code: String,
    position: String,
}

/// PostgreSQL errors may contain private rows or literal parameter values.
/// Keep the SQLSTATE and the position, never the statement or server detail.
pub(super) fn pg_error(err: postgres::Error) -> Error {
    let code = err
        .code()
        .map(|c| c.code())
        .unwrap_or("connection or protocol error");
    let position = match err.as_db_error().and_then(|d| d.position()) {
        Some(postgres::error::ErrorPosition::Original(p)) => format!(" at position {p}"),
        _ => String::new(),
    };
    Error::ToSqlConversionFailure(Box::new(PgError {
        code: code.to_owned(),
        position,
    }))
}

pub struct Session {
    client: RefCell<Client>,
    keys: HashMap<String, Vec<String>>,
    statements: RefCell<HashMap<String, Arc<Plan>>>,
    pub(super) changed: Cell<bool>,
    pub(super) in_transaction: Cell<bool>,
    aborted: Cell<bool>,
}

impl Session {
    pub(super) fn open(dsn: &str, personality: Personality) -> anyhow::Result<(Self, String)> {
        let mut client = crate::pg_connect::connect(dsn)?;
        schema::migrate(&mut client, personality)?;
        let keys = schema::primary_keys(&mut client)?;
        let version: String = client
            .query_one("SHOW server_version", &[])
            .map_err(pg_error)?
            .get(0);
        let session = Self {
            client: RefCell::new(client),
            keys,
            statements: RefCell::default(),
            changed: Cell::new(false),
            in_transaction: Cell::new(false),
            aborted: Cell::new(false),
        };
        Ok((session, version))
    }

    fn error(&self, err: postgres::Error) -> Error {
        if self.in_transaction.get() {
            self.aborted.set(true);
        }
        pg_error(err)
    }

    pub(super) fn batch(&self, sql: &str) -> Result<()> {
        let sql = if sql == crate::db::RADARR_MEDIA_INFO_STREAMS {
            schema::RADARR_MEDIA_INFO_STREAMS
        } else {
            sql
        };
        let mut words = sql.split(';').next().unwrap_or_default().split_ascii_whitespace();
        let command = words.next().unwrap_or_default();
        match command {
            // PostgreSQL handles vacuuming on its own. A database-wide
            // VACUUM could touch unrelated applications sharing the server.
            "VACUUM" => return Ok(()),
            "BEGIN" if self.in_transaction.get() => return Err(Error::InvalidQuery),
            // COMMIT on a failed PostgreSQL transaction silently rolls back.
            // Never report success if application code swallowed an error.
            "COMMIT" if self.aborted.get() => {
                return Err(Error::ToSqlConversionFailure(
                    "PostgreSQL transaction was aborted".into(),
                ))
            }
            _ => {}
        }
        self.client
            .borrow_mut()
            .batch_execute(sql)
            .map_err(|e| self.error(e))?;
        match command {
            "BEGIN" => self.in_transaction.set(true),
            // A savepoint recovers a failed row inside the same transaction.
            "ROLLBACK" if words.next() == Some("TO") => self.aborted.set(false),
            "COMMIT" | "ROLLBACK" => {
                self.in_transaction.set(false);
                self.aborted.set(false);
            }
            _ => self.changed.set(true),
        }
        Ok(())
    }

    pub(super) fn prepare(&self, source: &str) -> Result<Prepared<'_>> {
        if let Some(plan) = self.statements.borrow().get(source) {
            return Ok(Prepared {
                session: self,
                plan: plan.clone(),
            });
        }
        let translated = dialect::translate(source, &self.keys)?;
        let bindings = Bindings::new(&translated)?;
        let statement = self
            .client
            .borrow_mut()
            .prepare(&bindings.sql)
            .map_err(|e| self.error(e))?;
        let plan = Arc::new(Plan {
            statement,
            bindings,
            writes: translated.starts_with("INSERT ")
                || translated.starts_with("UPDATE ")
                || translated.starts_with("DELETE "),
        });
        // Bound the set of dynamically generated filters held on the server.
        let mut cache = self.statements.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(source.to_owned(), plan.clone());
        Ok(Prepared { session: self, plan })
    }
}

struct Bindings {
    sql: String,
    names: Vec<String>,
    order: Vec<usize>,
    count: usize,
}

impl Bindings {
    fn new(source: &str) -> Result<Self> {
        let mut sql = String::with_capacity(source.len());
        let mut names = Vec::new();
        let mut order = Vec::new();
        let mut count = 0;
        let mut prev = 0;
        // Each occurrence has its own type context (e.g. a null check
        // followed by an integer comparison using the same Rust value).
        for token in dialect::tokens(source)? {
            let idx = if let Some(n) = token.strip_prefix('?') {
                if n.is_empty() {
                    count
                } else {
                    n.parse::<usize>()
                        .ok()
                        .and_then(|i| i.checked_sub(1))
                        .ok_or(Error::InvalidQuery)?
                }
            } else if token.starts_with(':') && token != "::" {
                names.push(token.to_string());
                names.len() - 1
            } else {
                continue;
            };
            count = count.max(idx + 1);
            let start = token.as_ptr() as usize - source.as_ptr() as usize;
            sql.push_str(&source[prev..start]);
            order.push(idx);
            sql.push('$');
            sql.push_str(&order.len().to_string());
            prev = start + token.len();
        }
        sql.push_str(&source[prev..]);
        Ok(Self {
            sql,
            names,
            order,
            count,
        })
    }
}

struct Plan {
    statement: postgres::Statement,
    bindings: Bindings,
    writes: bool,
}

pub struct Prepared<'a> {
    session: &'a Session,
    plan: Arc<Plan>,
}

impl Prepared<'_> {
    pub(super) fn column_index(&self, name: &str) -> Result<usize> {
        name.position(self.plan.statement.columns())
    }

    fn bound<T>(
        &self,
        args: impl Params,
        f: impl FnOnce(&mut Client, &[&(dyn ToSql + Sync)]) -> std::result::Result<T, postgres::Error>,
    ) -> Result<T> {
        let bindings = &self.plan.bindings;
        let values: Vec<_> = args.values(&bindings.names)?.into_iter().map(Param).collect();
        if values.len() != bindings.count {
            return Err(Error::InvalidParameterCount(values.len(), bindings.count));
        }
        let args: Vec<_> = bindings
            .order
            .iter()
            .map(|&idx| &values[idx] as &(dyn ToSql + Sync))
            .collect();
        f(&mut self.session.client.borrow_mut(), &args).map_err(|e| self.session.error(e))
    }

    pub(super) fn execute(&self, args: impl Params) -> Result<usize> {
        let count = self.bound(args, |pg, params| pg.execute(&self.plan.statement, params))? as usize;
        if count > 0 {
            self.session.changed.set(true);
        }
        Ok(count)
    }

    pub(super) fn query(&self, args: impl Params) -> Result<Vec<postgres::Row>> {
        let rows = self.bound(args, |pg, params| pg.query(&self.plan.statement, params))?;
        if self.plan.writes {
            self.session.changed.set(true);
        }
        Ok(rows)
    }
}

// Use PostgreSQL's text input format for scalars. The prepared statement
// determines whether a number is e.g. int4, int8, or double precision.
struct Param(Value);

impl std::fmt::Debug for Param {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("parameter")
    }
}

impl ToSql for Param {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        match &self.0 {
            Value::Null => return Ok(IsNull::Yes),
            Value::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
            Value::Real(x) => out.extend_from_slice(x.to_string().as_bytes()),
            Value::Text(s) => out.extend_from_slice(s.as_bytes()),
            Value::Blob(b) => out.extend_from_slice(b),
        }
        Ok(IsNull::No)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        if matches!(self.0, Value::Blob(_)) {
            Format::Binary
        } else {
            Format::Text
        }
    }
    postgres::types::to_sql_checked!();
}

/// Reuse the store's existing decoders, without a SQLite connection.
pub(super) fn read<T: FromSql>(row: &postgres::Row, i: usize) -> Result<T> {
    macro_rules! get {
        ($t:ty, $convert:expr) => {
            row.try_get::<_, Option<$t>>(i)
                .map_err(pg_error)?
                .map_or(ValueRef::Null, $convert)
        };
    }
    let v = match *row.columns()[i].type_() {
        Type::BOOL => get!(bool, |n| ValueRef::Integer(i64::from(n))),
        Type::INT2 => get!(i16, |n| ValueRef::Integer(i64::from(n))),
        Type::INT4 => get!(i32, |n| ValueRef::Integer(i64::from(n))),
        Type::INT8 => get!(i64, ValueRef::Integer),
        Type::FLOAT4 => get!(f32, |n| ValueRef::Real(f64::from(n))),
        Type::FLOAT8 => get!(f64, ValueRef::Real),
        Type::BYTEA => get!(&[u8], ValueRef::Blob),
        _ => get!(&str, |s| ValueRef::Text(s.as_bytes())),
    };
    T::column_result(v).map_err(|e| Error::FromSqlConversionFailure(i, v.data_type(), Box::new(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_order_and_quoted_text() {
        let b = Bindings::new("SELECT ?2, ?1, '?3 '' :x', ?2, ?").unwrap();
        assert_eq!(b.sql, "SELECT $1, $2, '?3 '' :x', $3, $4");
        assert_eq!(b.order, [1, 0, 1, 2]);
        assert_eq!(b.count, 3);
        let b = Bindings::new("SELECT :a, :b, :a, ':excluded'").unwrap();
        assert_eq!(b.names, [":a", ":b", ":a"]);
    }
}
