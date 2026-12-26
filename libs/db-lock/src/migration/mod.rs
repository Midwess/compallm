use sea_orm_migration::prelude::*;

mod m20261226_000001_create_object_locks;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migration_table_name() -> DynIden {
        Alias::new("db_lock_migrations").into_iden()
    }

    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(m20261226_000001_create_object_locks::Migration)]
    }
}
