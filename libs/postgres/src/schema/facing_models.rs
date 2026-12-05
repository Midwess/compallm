use sea_orm::entity::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(
    rs_type = "String",
    db_type = "Enum",
    enum_name = "unknown_cost_policy"
)]
pub enum UnknownCostPolicy {
    #[sea_orm(string_value = "allow_and_record")]
    AllowAndRecord,
    #[sea_orm(string_value = "reject")]
    Reject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(
    rs_type = "String",
    db_type = "Enum",
    enum_name = "estimated_cost_policy"
)]
pub enum EstimatedCostPolicy {
    #[sea_orm(string_value = "allow_and_label")]
    AllowAndLabel,
    #[sea_orm(string_value = "reject")]
    Reject,
}

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(schema_name = "public", table_name = "facing_models")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    pub resource_id: BigDecimal,
    pub namespace: String,
    pub resource_key: String,
    pub revision: BigDecimal,
    pub set_fields: Vec<String>,
    pub organization_id: i64,
    pub router_id: i64,
    pub name: String,
    pub model_catalog_id: Option<BigDecimal>,
    pub price_book_id: Option<BigDecimal>,
    pub enabled: bool,
    pub unknown_cost_policy: Option<UnknownCostPolicy>,
    pub estimated_cost_policy: Option<EstimatedCostPolicy>,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::organizations::Entity",
        from = "Column::OrganizationId",
        to = "super::organizations::Column::Id"
    )]
    Organization,
}

impl Related<super::organizations::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Organization.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
