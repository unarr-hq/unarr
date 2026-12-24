//! Parameter lists passed by the stores. SQLite binds its original values
//! directly. PostgreSQL orders named parameters before sending them.
use rusqlite::ToSql;
#[cfg(feature = "postgres")]
use rusqlite::{
    types::{ToSqlOutput, Value},
    Error, Result,
};

pub trait Params {
    type Sqlite: rusqlite::Params;
    fn sqlite(self) -> Self::Sqlite;
    #[cfg(feature = "postgres")]
    fn values(self, names: &[String]) -> Result<Vec<Value>>;
}

#[cfg(feature = "postgres")]
fn value(v: impl ToSql) -> Result<Value> {
    match v.to_sql()? {
        ToSqlOutput::Owned(v) => Ok(v),
        ToSqlOutput::Borrowed(v) => {
            Value::try_from(v).map_err(|e| Error::ToSqlConversionFailure(Box::new(e)))
        }
        _ => Err(Error::InvalidQuery),
    }
}

macro_rules! arrays {
    ($($size:literal),*) => {$(
        impl<T: ToSql> Params for [T; $size] {
            type Sqlite = Self;
            fn sqlite(self) -> Self { self }
            #[cfg(feature = "postgres")]
            fn values(self, _: &[String]) -> Result<Vec<Value>> {
                self.into_iter().map(value).collect()
            }
        }
    )*}
}

arrays!(
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    29, 30, 31, 32
);

// The single impl of length zero lets Rust infer the type of [].
impl Params for [&(dyn ToSql + Send + Sync); 0] {
    type Sqlite = Self;
    fn sqlite(self) -> Self {
        self
    }
    #[cfg(feature = "postgres")]
    fn values(self, _: &[String]) -> Result<Vec<Value>> {
        Ok(vec![])
    }
}

impl Params for &[&dyn ToSql] {
    type Sqlite = Self;
    fn sqlite(self) -> Self {
        self
    }
    #[cfg(feature = "postgres")]
    fn values(self, _: &[String]) -> Result<Vec<Value>> {
        self.iter().map(value).collect()
    }
}

impl Params for &[(&str, &dyn ToSql)] {
    type Sqlite = Self;
    fn sqlite(self) -> Self {
        self
    }
    #[cfg(feature = "postgres")]
    fn values(self, names: &[String]) -> Result<Vec<Value>> {
        names
            .iter()
            .map(|name| {
                let (_, item) = self
                    .iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| Error::InvalidParameterName(name.clone()))?;
                value(item)
            })
            .collect()
    }
}

pub struct Iter<I>(I);

pub fn params_from_iter<I: IntoIterator>(args: I) -> Iter<I>
where
    I::Item: ToSql,
{
    Iter(args)
}

impl<I: IntoIterator> Params for Iter<I>
where
    I::Item: ToSql,
{
    type Sqlite = rusqlite::ParamsFromIter<I>;
    fn sqlite(self) -> Self::Sqlite {
        rusqlite::params_from_iter(self.0)
    }
    #[cfg(feature = "postgres")]
    fn values(self, _: &[String]) -> Result<Vec<Value>> {
        self.0.into_iter().map(value).collect()
    }
}
