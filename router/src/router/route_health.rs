use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use compallm_postgres::{next_id, schema::RouterRouteSchema, to_bigint};
use db_lock::Lease;
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, ExprTrait, ModelTrait, QueryFilter, QuerySelect,
    TransactionTrait,
    sea_query::{Alias, Expr, Func, LockBehavior, LockType},
};

use super::RouterError;

pub(super) type Routes = <RouterRouteSchema as ModelTrait>::Entity;
pub(super) type RouteColumn = <Routes as EntityTrait>::Column;
pub(super) const ROUTE_TABLE: &str = "router_routes";

const LEASE_SECONDS: NonZeroU32 = NonZeroU32::new(30).unwrap();
const PROBE_WINDOW: Duration = Duration::from_secs(25);

pub(super) struct Probe {
    lease: Lease,
    route_id: i64,
    expires: Instant,
}

impl Probe {
    pub(super) async fn try_claim(
        db: &DatabaseConnection,
        route_id: i64,
    ) -> Result<Option<Self>, RouterError> {
        let id = next_id()
            .await
            .map_err(|_| RouterError::State("could not allocate a probe ID"))?;
        let id = to_bigint(id).map_err(|_| RouterError::State("probe ID is out of range"))?;
        let transaction = db.begin().await.map_err(RouterError::Database)?;
        let expired = Routes::find_by_id(route_id)
            .select_only()
            .column(RouteColumn::Id)
            .filter(
                RouteColumn::UnavailableUntil
                    .into_expr()
                    .lte(statement_timestamp()),
            )
            .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
            .into_tuple::<i64>()
            .one(&transaction)
            .await
            .map_err(RouterError::Database)?;
        let probe = if expired.is_some() {
            let expires = Instant::now() + PROBE_WINDOW;
            Lease::try_acquire(&transaction, ROUTE_TABLE, route_id, id, LEASE_SECONDS)
                .await
                .map_err(RouterError::Database)?
                .map(|lease| Self {
                    lease,
                    route_id,
                    expires,
                })
        } else {
            None
        };
        transaction.commit().await.map_err(RouterError::Database)?;
        Ok(probe)
    }

    pub(super) fn remaining(&self) -> Duration {
        self.expires.saturating_duration_since(Instant::now())
    }

    pub(super) async fn finish(
        self,
        db: &DatabaseConnection,
        healthy: bool,
    ) -> Result<(), RouterError> {
        let transaction = db.begin().await.map_err(RouterError::Database)?;
        let until = if healthy {
            Expr::val(Option::<sea_orm::prelude::DateTimeWithTimeZone>::None)
        } else {
            cooldown_deadline()
        };
        // Claim and finish both lock the route before touching its lease.
        Routes::update_many()
            .col_expr(RouteColumn::UnavailableUntil, until)
            .filter(RouteColumn::Id.eq(self.route_id))
            .exec(&transaction)
            .await
            .map_err(RouterError::Database)?;
        if self
            .lease
            .release(&transaction)
            .await
            .map_err(RouterError::Database)?
        {
            transaction.commit().await.map_err(RouterError::Database)
        } else {
            transaction.rollback().await.map_err(RouterError::Database)
        }
    }

    pub(super) async fn release(self, db: &DatabaseConnection) -> Result<(), RouterError> {
        self.lease
            .release(db)
            .await
            .map_err(RouterError::Database)?;
        Ok(())
    }
}

pub(super) async fn start_cooldown(
    db: &DatabaseConnection,
    route_id: i64,
) -> Result<(), RouterError> {
    Routes::update_many()
        .col_expr(RouteColumn::UnavailableUntil, cooldown_deadline())
        .filter(RouteColumn::Id.eq(route_id))
        .filter(RouteColumn::UnavailableUntil.is_null())
        .exec(db)
        .await
        .map_err(RouterError::Database)?;
    Ok(())
}

pub(super) fn statement_timestamp() -> Expr {
    Func::cust(Alias::new("statement_timestamp")).into()
}

fn cooldown_deadline() -> Expr {
    Expr::from(Func::cust(Alias::new("clock_timestamp")))
        .add(Expr::val("5 minutes").cast_as("interval"))
}
