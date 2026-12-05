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

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(schema_name = "public", table_name = "routers")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    pub organization_id: i64,
    pub facing_model_revision_id: i64,
    pub selection_strategy: Option<SelectionStrategy>,
    pub required_capabilities: Option<Vec<Capability>>,
    pub retry_errors: Option<Vec<RetryError>>,
    pub max_attempts: Option<i32>,
    pub retries_per_target: Option<i32>,
    pub timeout_ms: Option<i32>,
    pub after_response_started: Option<RetryAfterResponseStarted>,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
