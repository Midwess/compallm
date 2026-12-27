use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use compallm_postgres::{next_id, schema::RouterRouteSchema, to_bigint};
use object_lock::Lease;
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

#[derive(Clone, Copy)]
pub(super) struct CooldownDuration(pub Duration);

pub(super) struct Probe {
    lease: Lease,
    route_id: i64,
    expires: Instant,
    cooldown: Duration,
}

impl Probe {
    pub(super) async fn try_claim(
        db: &DatabaseConnection,
        route_id: i64,
        cooldown: Duration,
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
            Lease::try_acquire(ROUTE_TABLE, route_id, id, LEASE_SECONDS)
                .await
                .map_err(RouterError::Database)?
                .map(|lease| Self {
                    lease,
                    route_id,
                    expires,
                    cooldown,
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
            cooldown_deadline(self.cooldown)
        };
        // Claim and finish both lock the route before touching its lease.
        Routes::update_many()
            .col_expr(RouteColumn::UnavailableUntil, until)
            .filter(RouteColumn::Id.eq(self.route_id))
            .exec(&transaction)
            .await
            .map_err(RouterError::Database)?;
        if self.lease.release().await.map_err(RouterError::Database)? {
            transaction.commit().await.map_err(RouterError::Database)
        } else {
            transaction.rollback().await.map_err(RouterError::Database)
        }
    }

    pub(super) async fn release(self) -> Result<(), RouterError> {
        self.lease.release().await.map_err(RouterError::Database)?;
        Ok(())
    }
}

pub(super) async fn start_cooldown(
    db: &DatabaseConnection,
    route_id: i64,
    cooldown: Duration,
) -> Result<(), RouterError> {
    Routes::update_many()
        .col_expr(RouteColumn::UnavailableUntil, cooldown_deadline(cooldown))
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

fn cooldown_deadline(cooldown: Duration) -> Expr {
    Expr::from(Func::cust(Alias::new("clock_timestamp")))
        .add(Expr::val(format!("{} seconds", cooldown.as_secs())).cast_as("interval"))
}
