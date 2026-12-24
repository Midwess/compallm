use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(schema_name = "public", table_name = "router_routes")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    pub router_id: i64,
    pub integrated_model_id: i64,
    pub name: String,
    pub priority: Option<i32>,
    pub weight: Option<BigDecimal>,
    pub unavailable: Option<DateTimeWithTimeZone>,
    pub probe_until: Option<DateTimeWithTimeZone>,
    pub probe_token: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
