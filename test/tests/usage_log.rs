use slatedb_grpc::proto::{Mutation, PutMutation, WriteRequest, mutation::Operation};
use std::{fs, io::Write, path::Path};

#[path = "support/usage_client.rs"]
mod usage_client;
#[path = "support/usage_server.rs"]
mod usage_server;

use usage_client::{OFFLINE, usage_log};
use usage_server::serve_usage;

fn request(keys: &[&'static str]) -> WriteRequest {
    let mutations = keys
        .iter()
        .map(|key| Mutation {
            operation: Some(Operation::Put(PutMutation {
                key: Some((*key).into()),
                value: Some("usage".into()),
                ttl: None,
            })),
        })
        .collect();
    WriteRequest {
        mutations,
        options: None,
    }
}

fn files(directory: &Path, extension: &str) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|found| found == extension) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

async fn stored_keys(db: &slatedb::Db) -> anyhow::Result<Vec<String>> {
    let mut rows = db.scan(..).await?;
    let mut keys = Vec::new();
    while let Some(row) = rows.next().await? {
        keys.push(String::from_utf8(row.key.to_vec())?);
    }
    Ok(keys)
}

#[tokio::test]
async fn usage_survives_an_outage_and_a_crash_during_a_write() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let log = usage_log(OFFLINE, directory.path())?;
    assert!(usage_log(OFFLINE, directory.path()).is_err());
    log.append(&request(&["a-attempt", "a-request"]))?;
    log.append(&request(&["b-attempt", "b-request"]))?;
    log.close().await;

    let [file] = files(directory.path(), "log")?.try_into().unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(file)?;
    file.write_all(&[200, 0, 0, 0, 1, 2, 3, 4, 5])?;

    let (db, endpoint, server) = serve_usage().await?;
    let log = usage_log(&endpoint, directory.path())?;
    log.append(&request(&["c-request"]))?;
    log.close().await;
    assert_eq!(
        stored_keys(&db).await?,
        [
            "a-attempt",
            "a-request",
            "b-attempt",
            "b-request",
            "c-request"
        ]
    );
    assert!(files(directory.path(), "log")?.is_empty());
    assert!(files(directory.path(), "damaged")?.is_empty());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn a_damaged_record_keeps_its_file_and_does_not_block_later_usage() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    for key in ["a", "b"] {
        let log = usage_log(OFFLINE, directory.path())?;
        log.append(&request(&[key]))?;
        log.close().await;
    }
    let damaged = files(directory.path(), "log")?.remove(0);
    let mut bytes = fs::read(&damaged)?;
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&damaged, bytes)?;

    let (db, endpoint, server) = serve_usage().await?;
    usage_log(&endpoint, directory.path())?.close().await;
    assert_eq!(stored_keys(&db).await?, ["b"]);
    assert!(files(directory.path(), "log")?.is_empty());
    assert_eq!(
        files(directory.path(), "damaged")?,
        [damaged.with_extension("damaged")]
    );
    server.abort();
    Ok(())
}
