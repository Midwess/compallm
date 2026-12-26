use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(schema_name = "public", table_name = "object_locks")]
pub struct Model {
    pub id: i64,
    #[sea_orm(primary_key, auto_increment = false)]
    pub table: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub record_id: i64,
    pub released_at: DateTimeWithTimeZone,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
