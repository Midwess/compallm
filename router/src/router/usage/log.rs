//! Collects usage records from the router workers and sends them to SlateDB in batches.
use super::wal::Wal;
use crate::router::RouterError;
use hero::cancellation::{CancellationToken, FutureExtension};
use prost::Message;
use slatedb_grpc::proto::{WaitForDurabilityRequest, WriteRequest, slate_db_client::SlateDbClient};
use std::{cell::RefCell, io, path::Path, thread, time::Duration};
use tokio::sync::{Notify, mpsc};
use tonic::{
    Code, Request, Status,
    metadata::{Ascii, MetadataValue},
    service::{Interceptor, interceptor::InterceptedService},
    transport::{Channel, ClientTlsConfig, Endpoint},
};

const PUSH_INTERVAL: Duration = Duration::from_secs(3);
/// A push starts early once this much is waiting.
const PUSH_BYTES: u64 = 1024 * 1024;
const SYNC_INTERVAL: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounds the last push when the process stops. What is left is sent after the next start.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// Records waiting for the disk. They are lost if the process crashes.
const QUEUED_RECORDS: usize = 16 * 1024;

type Client = SlateDbClient<InterceptedService<Channel, Credential>>;

#[derive(Clone)]
struct Credential(Option<MetadataValue<Ascii>>);

impl Interceptor for Credential {
    fn call(&mut self, mut request: Request<()>) -> Result<Request<()>, Status> {
        if let Some(value) = &self.0 {
            request
                .metadata_mut()
                .insert("authorization", value.clone());
        }
        Ok(request)
    }
}

/// Where the router keeps usage records and where it sends them.
pub struct UsageLogConfig<'a> {
    pub endpoint: &'a str,
    pub password: Option<&'a str>,
    pub directory: &'a Path,
    /// New records are dropped while the files in the directory hold this much.
    pub max_bytes: u64,
}

/// Usage records of every router in the process.
///
/// Records go to a file on local disk first, so they survive a crash of the process and an outage
/// of SlateDB. One thread owns the files and the SlateDB connection.
#[derive(Clone)]
pub struct UsageLog {
    records: mpsc::Sender<Vec<u8>>,
    stop: CancellationToken,
    stopped: CancellationToken,
}

impl UsageLog {
    pub fn open(config: &UsageLogConfig<'_>) -> io::Result<Self> {
        let endpoint = endpoint(config.endpoint)?;
        let credential = credential(config.password)?;
        let wal = Wal::open(config.directory, config.max_bytes)?;
        let (records, receiver) = mpsc::channel(QUEUED_RECORDS);
        let log = Self {
            records,
            stop: CancellationToken::new(),
            stopped: CancellationToken::new(),
        };
        let (stop, stopped) = (log.stop.clone(), log.stopped.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        thread::Builder::new()
            .name("usage log".into())
            .spawn(move || {
                let _stopped = stopped.drop_guard();
                runtime.block_on(async {
                    let client =
                        SlateDbClient::with_interceptor(endpoint.connect_lazy(), credential);
                    run(wal, client, receiver, stop).await;
                });
            })?;
        Ok(log)
    }

    /// Hands over every row of one client request. SlateDB stores them together.
    pub fn append(&self, request: &WriteRequest) -> Result<(), RouterError> {
        self.records
            .try_send(request.encode_to_vec())
            .map_err(|_| RouterError::UsageLogUnavailable)
    }

    /// Writes what is queued, tries to send it, and releases the directory.
    pub async fn close(&self) {
        self.stop.cancel();
        self.stopped.cancelled().await;
    }
}

fn endpoint(address: &str) -> io::Result<Endpoint> {
    let uri: http::Uri = address.parse().map_err(io::Error::other)?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.host().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SLATEDB_ENDPOINT must be an HTTP or HTTPS endpoint",
        ));
    }
    let endpoint = Endpoint::from_shared(uri.to_string())
        .map_err(io::Error::other)?
        .connect_timeout(CONNECT_TIMEOUT);
    if uri.scheme_str() == Some("https") {
        return endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(io::Error::other);
    }
    Ok(endpoint)
}

fn credential(password: Option<&str>) -> io::Result<Credential> {
    let value = password
        .map(|password| format!("Bearer {password}").parse::<MetadataValue<Ascii>>())
        .transpose()
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SLATEDB_PASSWORD must be a valid bearer token",
            )
        })?;
    Ok(Credential(value.map(|mut value| {
        value.set_sensitive(true);
        value
    })))
}

async fn run(
    wal: Wal,
    mut client: Client,
    mut records: mpsc::Receiver<Vec<u8>>,
    stop: CancellationToken,
) {
    let wal = RefCell::new(wal);
    let full = Notify::new();
    let written = CancellationToken::new();

    let write = async {
        let mut dropped = 0_u64;
        let mut unsynced = false;
        let mut sync = CancellationToken::new();
        loop {
            let record = tokio::select! {
                biased;
                _ = stop.cancelled(), if !records.is_closed() => {
                    records.close();
                    continue;
                }
                _ = sync.cancelled(), if unsynced => None,
                record = records.recv() => match record {
                    Some(record) => Some(record),
                    None => break,
                },
            };
            let mut wal = wal.borrow_mut();
            let Some(record) = record else {
                unsynced = false;
                if let Err(error) = wal.sync() {
                    tracing::warn!(%error, "could not sync the usage WAL");
                }
                continue;
            };
            match wal.append(&record) {
                Ok(()) => {
                    if dropped != 0 {
                        tracing::error!(dropped, "usage records are written again");
                        dropped = 0;
                    }
                    if !unsynced {
                        unsynced = true;
                        sync = CancellationToken::timeout(SYNC_INTERVAL);
                    }
                }
                Err(error) => {
                    if dropped == 0 {
                        tracing::error!(%error, "dropping usage records");
                    }
                    dropped += 1;
                }
            }
            if wal.unstored_bytes() >= PUSH_BYTES {
                full.notify_one();
            }
        }
        if dropped != 0 {
            tracing::error!(dropped, "usage records were dropped");
        }
        written.cancel();
    };

    let push = async {
        let mut healthy = push(&wal, &mut client, true).await;
        loop {
            let interval = CancellationToken::timeout(PUSH_INTERVAL);
            tokio::select! {
                biased;
                _ = written.cancelled() => break,
                _ = interval.cancelled() => {}
                _ = full.notified(), if healthy => {}
            }
            healthy = push(&wal, &mut client, healthy).await;
        }
        let deadline = CancellationToken::timeout(CLOSE_TIMEOUT);
        let _ = push(&wal, &mut client, healthy)
            .with_cancel(&deadline)
            .await;
    };
    tokio::join!(write, push);

    let mut wal = wal.into_inner();
    wal.finish();
    let bytes = wal.unstored_bytes();
    if bytes != 0 {
        tracing::warn!(bytes, "usage records stay on disk until the next start");
    }
}

/// Sends what was waiting when the call started. Returns whether SlateDB accepted it.
async fn push(wal: &RefCell<Wal>, client: &mut Client, was_healthy: bool) -> bool {
    let mut waiting = wal.borrow().unstored_bytes();
    while waiting != 0 {
        let mut batch = match wal.borrow_mut().next_batch() {
            Ok(Some(batch)) => batch,
            Ok(None) => break,
            Err(error) => {
                if was_healthy {
                    tracing::error!(%error, "could not read the usage WAL");
                }
                return false;
            }
        };
        let rejected = match store(client, std::mem::take(&mut batch.request)).await {
            Ok(()) => false,
            // Sending the same records again cannot succeed.
            Err(status) if status.code() == Code::InvalidArgument => {
                tracing::error!(%status, "SlateDB rejected usage records");
                true
            }
            Err(status) => {
                if was_healthy {
                    tracing::warn!(%status, "could not store usage; records stay on disk");
                }
                return false;
            }
        };
        let mut wal = wal.borrow_mut();
        let before = wal.unstored_bytes();
        wal.mark_stored(&batch, rejected);
        waiting = waiting.saturating_sub(before - wal.unstored_bytes());
    }
    if let Err(error) = wal.borrow_mut().next_batch() {
        tracing::warn!(%error, "could not clean up the usage WAL");
    }
    if !was_healthy {
        tracing::warn!("usage is stored again");
    }
    true
}

/// Returns once the records are in object storage. Their keys hold the row ID, so sending them
/// again after a failure replaces the same rows.
async fn store(client: &mut Client, request: WriteRequest) -> Result<(), Status> {
    let deadline = CancellationToken::timeout(REQUEST_TIMEOUT);
    async {
        let sequence_number = client.write(request).await?.into_inner().sequence_number;
        if sequence_number.is_none() {
            return Err(Status::internal("write receipt has no sequence number"));
        }
        client
            .wait_for_durability(WaitForDurabilityRequest { sequence_number })
            .await?;
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .unwrap_or_else(|_| Err(Status::deadline_exceeded("usage storage timed out")))
}
