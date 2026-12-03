use crate::catalog::entities::Capability;
use sea_orm::entity::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "selection_strategy")]
pub enum SelectionStrategy {
    #[sea_orm(string_value = "ordered")]
    Ordered,
    #[sea_orm(string_value = "weighted")]
    Weighted,
    #[sea_orm(string_value = "least_busy")]
    LeastBusy,
    #[sea_orm(string_value = "latency")]
    Latency,
    #[sea_orm(string_value = "cost")]
    Cost,
    #[sea_orm(string_value = "usage")]
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "retry_error")]
pub enum RetryError {
    #[sea_orm(string_value = "rate_limited")]
    RateLimited,
    #[sea_orm(string_value = "service_unavailable")]
    ServiceUnavailable,
    #[sea_orm(string_value = "connection_failed")]
    ConnectionFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(
    rs_type = "String",
    db_type = "Enum",
    enum_name = "retry_after_response_started"
)]
pub enum RetryAfterResponseStarted {
    #[sea_orm(string_value = "never")]
    Never,
}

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
#[sea_orm(schema_name = "public", table_name = "models")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    pub resource_id: BigDecimal,
    pub namespace: String,
    pub resource_key: String,
    pub revision: BigDecimal,
    pub set_fields: Vec<String>,
    pub organization_id: i64,
    pub name: String,
    pub model_catalog_id: Option<BigDecimal>,
    pub price_book_id: Option<BigDecimal>,
    pub enabled: bool,
    pub selection_strategy: Option<SelectionStrategy>,
    pub required_capabilities: Option<Vec<Capability>>,
    pub retry_errors: Option<Vec<RetryError>>,
    pub max_attempts: Option<i32>,
    pub retries_per_target: Option<i32>,
    pub timeout_ms: Option<i32>,
    pub after_response_started: Option<RetryAfterResponseStarted>,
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
