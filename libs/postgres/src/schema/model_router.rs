use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(schema_name = "public", table_name = "model_router")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    pub organization_id: i64,
    pub model_id: i64,
    pub rule_id: Option<BigDecimal>,
    pub name: String,
    pub model_catalog_id: BigDecimal,
    pub target_id: i64,
    pub integrated_provider_id: i64,
    pub integrated_provider_model_id: Option<i64>,
    pub priority: Option<i32>,
    pub weight: Option<BigDecimal>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
