use std::num::NonZeroU32;

use compallm_core::persistent::DbContext;
use compallm_postgres::{
    postgres_connection::PostgresConnection,
    sea_orm::{
        ConnectionTrait, DbErr, EntityTrait, QueryFilter, Select,
        sea_query::{Alias, Expr, ExprTrait, Func, OnConflict, Query, SelectStatement},
    },
};

/// Filters a query using the leases visible at the start of the statement.
pub trait LeaseQueryExt {
    /// Excludes active leases for `table`. Pass a qualified outer record ID expression.
    /// Use the same table key for filtering and acquiring. Reserve `object_lock_lease` for the subquery.
    fn skip_leased(self, table: &str, record_id: Expr) -> Self;
}

impl<E: EntityTrait> LeaseQueryExt for Select<E> {
    fn skip_leased(self, table: &str, record_id: Expr) -> Self {
        self.filter(no_active_lease(table, record_id))
    }
}

impl LeaseQueryExt for SelectStatement {
    fn skip_leased(mut self, table: &str, record_id: Expr) -> Self {
        self.and_where(no_active_lease(table, record_id));
        self
    }
}

fn no_active_lease(table: &str, record_id: Expr) -> Expr {
    let lease = Alias::new("object_lock_lease");
    let mut query = Query::select();
    query
        .expr(Expr::val(1))
        .from_as(lock_table(), lease.clone())
        .and_where(Expr::col((lease.clone(), Alias::new("table"))).eq(table))
        .and_where(Expr::col((lease.clone(), Alias::new("record_id"))).eq(record_id))
        .and_where(
            Expr::col((lease, Alias::new("released_at")))
                .gt(Func::cust(Alias::new("statement_timestamp"))),
        );
    Expr::exists(query).not()
}

/// Ownership of one acquisition of a record lease.
pub struct Lease {
    table: String,
    record_id: i64,
    id: i64,
}

impl Lease {
    /// Inserts a lease or replaces an expired one. Pass a fresh `id` for every attempt.
    /// Returns `None` if a live lease already exists.
    /// If called in a transaction, commit it before starting work under the lease.
    pub async fn try_acquire(
        table: &str,
        record_id: i64,
        id: i64,
        ttl_seconds: NonZeroU32,
    ) -> Result<Option<Self>, DbErr> {
        let context = DbContext::current().map_err(context_error)?;
        let db = PostgresConnection::from_context(&context).map_err(context_error)?;
        let table_col = Alias::new("table");
        let record_col = Alias::new("record_id");
        let id_col = Alias::new("id");
        let released_at = Alias::new("released_at");
        let expires =
            clock_timestamp().add(Expr::val(format!("{ttl_seconds} seconds")).cast_as("interval"));
        let mut insert = Query::insert();
        insert
            .into_table(lock_table())
            .columns([
                table_col.clone(),
                record_col.clone(),
                id_col.clone(),
                released_at.clone(),
            ])
            .values_panic([table.into(), record_id.into(), id.into(), expires.clone()])
            .on_conflict(
                OnConflict::columns([table_col, record_col])
                    .update_column(id_col.clone())
                    .value(released_at.clone(), expires)
                    .action_and_where(
                        Expr::col((Alias::new("object_locks"), released_at)).lte(clock_timestamp()),
                    )
                    .to_owned(),
            )
            .returning_col(id_col);

        Ok(db.query_one(&insert).await?.map(|_| Self {
            table: table.to_owned(),
            record_id,
            id,
        }))
    }

    /// Deletes the lease only if this acquisition still owns it and it has not expired.
    pub async fn release(&self) -> Result<bool, DbErr> {
        let context = DbContext::current().map_err(context_error)?;
        let db = PostgresConnection::from_context(&context).map_err(context_error)?;
        let mut delete = Query::delete();
        delete
            .from_table(lock_table())
            .and_where(Expr::col(Alias::new("table")).eq(self.table.as_str()))
            .and_where(Expr::col(Alias::new("record_id")).eq(self.record_id))
            .and_where(Expr::col(Alias::new("id")).eq(self.id))
            .and_where(Expr::col(Alias::new("released_at")).gt(clock_timestamp()));
        Ok(db.execute(&delete).await?.rows_affected() == 1)
    }
}

fn context_error(error: impl std::fmt::Display) -> DbErr {
    DbErr::Custom(format!("could not get current PostgreSQL context: {error}"))
}

fn lock_table() -> (Alias, Alias) {
    (Alias::new("public"), Alias::new("object_locks"))
}

fn clock_timestamp() -> Expr {
    Func::cust(Alias::new("clock_timestamp")).into()
}
