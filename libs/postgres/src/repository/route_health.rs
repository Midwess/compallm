use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, DbErr, EntityTrait, ExprTrait, QueryFilter,
    QuerySelect, QueryTrait, Set,
    sea_query::{Alias, Expr, Func, LockBehavior, LockType},
};
use uuid::Uuid;

use crate::schema::router_routes::{ActiveModel, Column, Entity};

const PROBE_LEASE_SECONDS: i32 = 60;
const COOLDOWN_SECONDS: i32 = 120;

#[derive(Clone, Copy)]
pub struct RouteHealth {
    id: i64,
    router_id: i64,
    probe: Option<Uuid>,
}

impl RouteHealth {
    pub fn new(id: i64, router_id: i64) -> Self {
        Self {
            id,
            router_id,
            probe: None,
        }
    }

    pub fn is_probe(self) -> bool {
        self.probe.is_some()
    }

    pub async fn claim(mut self, db: &DatabaseConnection) -> Result<Option<Self>, DbErr> {
        let candidate = Entity::find_by_id(self.id)
            .select_only()
            .column(Column::Id)
            .filter(Column::RouterId.eq(self.router_id))
            .filter(
                Column::Unavailable
                    .into_expr()
                    .lte(Expr::current_timestamp()),
            )
            .filter(
                Condition::any().add(Column::ProbeUntil.is_null()).add(
                    Column::ProbeUntil
                        .into_expr()
                        .lte(Expr::current_timestamp()),
                ),
            )
            .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
            .into_query();
        let token = Uuid::new_v4();
        let result = Entity::update_many()
            .filter(Column::Id.in_subquery(candidate))
            .set(ActiveModel {
                probe_token: Set(Some(token)),
                ..Default::default()
            })
            .col_expr(Column::ProbeUntil, after(PROBE_LEASE_SECONDS))
            .exec(db)
            .await?;
        if result.rows_affected == 0 {
            return Ok(None);
        }
        self.probe = Some(token);
        Ok(Some(self))
    }

    pub async fn record_success(self, db: &DatabaseConnection) -> Result<(), DbErr> {
        let Some(token) = self.probe else {
            return Ok(());
        };
        Entity::update_many()
            .filter(Column::Id.eq(self.id))
            .filter(Column::RouterId.eq(self.router_id))
            .filter(Column::ProbeToken.eq(token))
            .set(ActiveModel {
                unavailable: Set(None),
                probe_token: Set(None),
                probe_until: Set(None),
                ..Default::default()
            })
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn record_failure(self, db: &DatabaseConnection) -> Result<(), DbErr> {
        let condition = match self.probe {
            Some(token) => Column::ProbeToken.eq(token),
            None => Column::Unavailable.is_null(),
        };
        Entity::update_many()
            .filter(Column::Id.eq(self.id))
            .filter(Column::RouterId.eq(self.router_id))
            .filter(condition)
            .set(ActiveModel {
                probe_token: Set(None),
                probe_until: Set(None),
                ..Default::default()
            })
            .col_expr(Column::Unavailable, after(COOLDOWN_SECONDS))
            .exec(db)
            .await?;
        Ok(())
    }
}

fn after(seconds: i32) -> Expr {
    Expr::current_timestamp().add(Func::cust(Alias::new("make_interval")).args([
        Expr::val(0),
        Expr::val(0),
        Expr::val(0),
        Expr::val(0),
        Expr::val(0),
        Expr::val(0),
        Expr::val(f64::from(seconds)),
    ]))
}
