mod app;
mod tasks;

use app::App;
use compallm_postgres::Migrator;
use loco_rs::{
    app::Hooks,
    cli,
    environment::{Environment, resolve_from_env},
};
use std::error::Error;
#[hero::main(memory = "lean")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().nth(1).as_deref() == Some("generate") {
        if std::env::args().len() != 2 {
            return Err("generate accepts no arguments".into());
        }
        return compallm_api::generation::generate();
    }
    if std::env::args().nth(1).as_deref() == Some("storage") {
        if std::env::args().nth(2).as_deref() != Some("setup") || std::env::args().len() != 3 {
            return Err("usage: storage setup".into());
        }
        return compallm_api::storage::setup().await;
    }
    if std::env::args().nth(1).as_deref() == Some("db-lock") {
        if std::env::args().nth(2).as_deref() != Some("migrate") || std::env::args().len() != 3 {
            return Err("usage: db-lock migrate".into());
        }
        let config = App::load_config(&Environment::from(resolve_from_env())).await?;
        let database = loco_rs::db::connect(&config.database).await?;
        loco_rs::db::migrate::<db_lock::Migrator>(&database).await?;
        return Ok(());
    }
    cli::main::<App, Migrator>()
        .await
        .map_err(|error| Box::new(error) as Box<dyn Error>)
}
