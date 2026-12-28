use bytes::{Bytes, BytesMut};
use slatedb::object_store::memory::InMemory;
use slatedb::{Db, MergeOperator, MergeOperatorError, admin::Admin};
use slatedb_grpc::{AdminService, DbService, PasswordAuth, proto};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::service::{Interceptor, InterceptorLayer};
use tonic::transport::{Channel, Endpoint, Server};
use tonic::{Code, Request};

use proto::slate_db_admin_client::SlateDbAdminClient;
use proto::slate_db_admin_server::SlateDbAdminServer;
use proto::slate_db_client::SlateDbClient;
use proto::slate_db_server::SlateDbServer;

type Client = SlateDbClient<Channel>;

struct Append;

impl MergeOperator for Append {
    fn merge(
        &self,
        _: &Bytes,
        previous: Option<Bytes>,
        operand: Bytes,
    ) -> Result<Bytes, MergeOperatorError> {
        let previous = previous.unwrap_or_default();
        let mut bytes = BytesMut::with_capacity(previous.len() + operand.len());
        bytes.extend_from_slice(&previous);
        bytes.extend_from_slice(&operand);
        Ok(bytes.freeze())
    }
}

struct TestServer {
    admin: SlateDbAdminClient<Channel>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), tonic::transport::Error>>,
}

impl TestServer {
    async fn start() -> (Self, Client) {
        Self::with_store(Arc::new(InMemory::new())).await
    }

    async fn with_store(store: Arc<InMemory>) -> (Self, Client) {
        Self::with_auth(store, None).await
    }

    async fn with_auth(store: Arc<InMemory>, mut auth: Option<PasswordAuth>) -> (Self, Client) {
        let db = Db::builder("grpc-test", store.clone())
            .with_merge_operator(Arc::new(Append))
            .build()
            .await
            .unwrap();
        let data = DbService::new(Arc::new(db));
        let admin = Admin::builder("grpc-test", store).build();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(
            Server::builder()
                .layer(InterceptorLayer::new(move |request| match &mut auth {
                    Some(auth) => auth.call(request),
                    None => Ok(request),
                }))
                .add_service(SlateDbServer::new(data.clone()))
                .add_service(SlateDbAdminServer::new(AdminService::new(data, admin)))
                .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                    let _ = stopped.await;
                }),
        );
        let channel = Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .timeout(Duration::from_secs(10))
            .connect()
            .await
            .unwrap();
        (
            Self {
                admin: SlateDbAdminClient::new(channel.clone()),
                stop,
                task,
            },
            Client::new(channel),
        )
    }

    async fn stop(mut self) {
        self.admin
            .close(proto::CloseRequest::default())
            .await
            .unwrap();
        drop(self.admin);
        self.stop.send(()).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn password_protects_database_and_admin_rpcs() {
    const CREDENTIAL: &str = "Bearer test-password_42";
    let auth = PasswordAuth::new("test-password_42").unwrap();
    let (mut server, mut client) =
        TestServer::with_auth(Arc::new(InMemory::new()), Some(auth)).await;
    assert_eq!(
        client.get(get(b"key", None)).await.unwrap_err().code(),
        Code::Unauthenticated
    );

    for credentials in [
        vec!["Bearer wrong"],
        vec!["Basic test-password_42"],
        vec![CREDENTIAL, CREDENTIAL],
    ] {
        let mut request = Request::new(proto::CloseRequest::default());
        for credential in credentials {
            request
                .metadata_mut()
                .append("authorization", credential.parse().unwrap());
        }
        assert_eq!(
            server.admin.close(request).await.unwrap_err().code(),
            Code::Unauthenticated
        );
    }

    let mut request = Request::new(get(b"key", None));
    request
        .metadata_mut()
        .insert("authorization", CREDENTIAL.parse().unwrap());
    assert!(
        client
            .get(request)
            .await
            .unwrap()
            .into_inner()
            .value
            .is_none()
    );

    let mut request = Request::new(proto::CloseRequest::default());
    request
        .metadata_mut()
        .insert("authorization", CREDENTIAL.parse().unwrap());
    server.admin.close(request).await.unwrap();
    drop(client);
    drop(server.admin);
    server.stop.send(()).unwrap();
    server.task.await.unwrap().unwrap();
}

fn get(key: &'static [u8], view: Option<proto::read_view::Target>) -> proto::GetRequest {
    proto::GetRequest {
        key: Some(Bytes::from_static(key)),
        view: view.map(|target| proto::ReadView {
            target: Some(target),
        }),
        ..Default::default()
    }
}

fn put(key: &'static [u8], value: &'static [u8]) -> proto::PutMutation {
    proto::PutMutation {
        key: Some(Bytes::from_static(key)),
        value: Some(Bytes::from_static(value)),
        ttl: None,
    }
}

fn delete(key: &'static [u8]) -> proto::DeleteMutation {
    proto::DeleteMutation {
        key: Some(Bytes::from_static(key)),
    }
}

fn put_mutation(key: &'static [u8], value: &'static [u8]) -> proto::Mutation {
    proto::Mutation {
        operation: Some(proto::mutation::Operation::Put(put(key, value))),
    }
}

#[tokio::test]
async fn database_rpcs_write_read_and_stream_rows() {
    let (server, mut client) = TestServer::start().await;
    let empty_range = proto::ScanPrefixRequest {
        prefix: Some(Bytes::from_static(b"p/")),
        subrange: Some(proto::KeyRange {
            start: None,
            end: Some(proto::KeyBound {
                key: Some(Bytes::new()),
                inclusive: Some(false),
            }),
        }),
        ..Default::default()
    };
    assert_eq!(
        client.scan_prefix(empty_range).await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    let missing = client.get(get(b"p/a", None)).await.unwrap().into_inner();
    assert_eq!(missing.value, None);
    client
        .put(proto::PutRequest {
            put: Some(put(b"p/a", b"")),
            options: None,
        })
        .await
        .unwrap();
    let empty = client.get(get(b"p/a", None)).await.unwrap().into_inner();
    assert_eq!(empty.value, Some(Bytes::new()));
    client
        .merge(proto::MergeRequest {
            merge: Some(proto::MergeMutation {
                key: Some(Bytes::from_static(b"p/a")),
                operand: Some(Bytes::from_static(b"merged")),
                ttl: None,
            }),
            options: None,
        })
        .await
        .unwrap();
    let write = client
        .write(proto::WriteRequest {
            mutations: vec![
                put_mutation(b"p/b", b"next"),
                put_mutation(b"other", b"last"),
            ],
            options: None,
        })
        .await
        .unwrap()
        .into_inner();
    client
        .wait_for_durability(proto::WaitForDurabilityRequest {
            sequence_number: write.sequence_number,
        })
        .await
        .unwrap();
    let entry = client
        .get_key_value(get(b"p/a", None))
        .await
        .unwrap()
        .into_inner()
        .entry
        .unwrap();
    assert_eq!(entry.value.unwrap(), "merged");
    let mut scan = client
        .scan(proto::ScanRequest::default())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(scan.message().await.unwrap().unwrap().key.unwrap(), "other");
    assert_eq!(scan.message().await.unwrap().unwrap().key.unwrap(), "p/a");
    assert_eq!(scan.message().await.unwrap().unwrap().key.unwrap(), "p/b");
    assert!(scan.message().await.unwrap().is_none());
    let mut prefix = client
        .scan_prefix(proto::ScanPrefixRequest {
            prefix: Some(Bytes::from_static(b"p/")),
            subrange: Some(proto::KeyRange {
                start: Some(proto::KeyBound {
                    key: Some(Bytes::from_static(b"a")),
                    inclusive: Some(false),
                }),
                end: None,
            }),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(prefix.message().await.unwrap().unwrap().key.unwrap(), "p/b");
    assert!(prefix.message().await.unwrap().is_none());
    client
        .delete(proto::DeleteRequest {
            delete: Some(delete(b"p/a")),
            options: None,
        })
        .await
        .unwrap();
    let mut raw = client
        .scan_prefix_by_recency(proto::ScanPrefixByRecencyRequest {
            prefix: Some(Bytes::from_static(b"p/a")),
            options: None,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(matches!(
        raw.message().await.unwrap().unwrap().data,
        Some(proto::row_entry::Data::Tombstone(()))
    ));
    drop(raw);
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn transactions_and_snapshots_preserve_their_read_views() {
    use proto::read_view::Target;
    let (server, mut client) = TestServer::start().await;
    client
        .put(proto::PutRequest {
            put: Some(put(b"key", b"old")),
            options: None,
        })
        .await
        .unwrap();
    let snapshot = client
        .create_snapshot(())
        .await
        .unwrap()
        .into_inner()
        .snapshot
        .unwrap();
    let transaction = client
        .begin_transaction(proto::BeginTransactionRequest::default())
        .await
        .unwrap()
        .into_inner()
        .transaction
        .unwrap();
    client
        .write_transaction(proto::WriteTransactionRequest {
            transaction: Some(transaction.clone()),
            mutations: vec![put_mutation(b"key", b"new")],
        })
        .await
        .unwrap();
    let staged = client
        .get(get(b"key", Some(Target::Transaction(transaction.clone()))))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(staged.value.unwrap(), "new");
    assert_eq!(
        client
            .get(get(b"key", None))
            .await
            .unwrap()
            .into_inner()
            .value
            .unwrap(),
        "old"
    );
    client
        .commit_transaction(proto::CommitTransactionRequest {
            transaction: Some(transaction.clone()),
            options: None,
        })
        .await
        .unwrap();
    assert_eq!(
        client
            .get(get(b"key", None))
            .await
            .unwrap()
            .into_inner()
            .value
            .unwrap(),
        "new"
    );
    let original = client
        .get(get(b"key", Some(Target::Snapshot(snapshot.clone()))))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(original.value.unwrap(), "old");
    client.release_snapshot(snapshot.clone()).await.unwrap();
    assert_eq!(
        client
            .get(get(b"key", Some(Target::Snapshot(snapshot))))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    assert_eq!(
        client
            .get(get(b"key", Some(Target::Transaction(transaction))))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    let transaction = client
        .begin_transaction(proto::BeginTransactionRequest::default())
        .await
        .unwrap()
        .into_inner()
        .transaction
        .unwrap();
    client
        .mark_transaction_read(proto::TransactionKeysRequest {
            transaction: Some(transaction.clone()),
            keys: vec![Bytes::from_static(b"key")],
        })
        .await
        .unwrap();
    client
        .unmark_transaction_write(proto::TransactionKeysRequest {
            transaction: Some(transaction.clone()),
            keys: vec![Bytes::from_static(b"key")],
        })
        .await
        .unwrap();
    client
        .rollback_transaction(transaction.clone())
        .await
        .unwrap();
    assert_eq!(
        client
            .get(get(b"key", Some(Target::Transaction(transaction))))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn admin_close_updates_subscribers_and_requires_restart() {
    let store = Arc::new(InMemory::new());
    let (mut server, mut client) = TestServer::with_store(store.clone()).await;
    let admin = &mut server.admin;
    admin.open(()).await.unwrap();
    let mut updates = admin.subscribe_status(()).await.unwrap().into_inner();
    let first = updates.message().await.unwrap().unwrap();
    assert_eq!(first.close_reason, None);
    let manifest = admin.get_manifest(()).await.unwrap().into_inner();
    let json: serde_json::Value = serde_json::from_slice(&manifest.json.unwrap()).unwrap();
    assert_eq!(json["id"].as_u64(), manifest.id);
    let snapshot = client
        .create_snapshot(())
        .await
        .unwrap()
        .into_inner()
        .snapshot
        .unwrap();
    let transaction = client
        .begin_transaction(proto::BeginTransactionRequest::default())
        .await
        .unwrap()
        .into_inner()
        .transaction
        .unwrap();
    let receipt = client
        .put(proto::PutRequest {
            put: Some(put(b"test", b"retained")),
            options: None,
        })
        .await
        .unwrap()
        .into_inner();
    for flush in [proto::FlushType::Wal, proto::FlushType::Memtable] {
        admin
            .flush(proto::FlushRequest {
                flush_type: Some(flush.into()),
            })
            .await
            .unwrap();
    }
    admin.refresh_manifest(()).await.unwrap();
    let latest = admin.get_status(()).await.unwrap().into_inner();
    assert!(latest.durable_sequence_number >= receipt.sequence_number);
    admin.close(proto::CloseRequest::default()).await.unwrap();
    let final_status = tokio::time::timeout(Duration::from_secs(5), async {
        let mut last = first;
        while let Some(update) = updates.message().await.unwrap() {
            last = update;
        }
        last
    })
    .await
    .unwrap();
    assert_eq!(
        final_status.close_reason,
        Some(proto::CloseReason::Clean.into())
    );
    assert_eq!(
        admin
            .get_status(())
            .await
            .unwrap()
            .into_inner()
            .close_reason,
        final_status.close_reason
    );
    let mut closed = admin.subscribe_status(()).await.unwrap().into_inner();
    assert_eq!(
        closed.message().await.unwrap().unwrap().close_reason,
        final_status.close_reason
    );
    assert!(closed.message().await.unwrap().is_none());
    assert_eq!(
        client.get(get(b"test", None)).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(
        admin.open(()).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    drop(client);
    server.stop().await;
    let (server, mut client) = TestServer::with_store(store).await;
    assert_eq!(
        client
            .get(get(b"test", None))
            .await
            .unwrap()
            .into_inner()
            .value
            .unwrap(),
        "retained"
    );
    assert_eq!(
        client.release_snapshot(snapshot).await.unwrap_err().code(),
        tonic::Code::NotFound
    );
    assert_eq!(
        client
            .rollback_transaction(transaction)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn checkpoint_results_survive_multiple_waiters_and_restart() {
    let store = Arc::new(InMemory::new());
    let (mut server, client) = TestServer::with_store(store.clone()).await;
    let admin = &mut server.admin;
    let reference = admin
        .begin_checkpoint(proto::CreateCheckpointRequest {
            scope: Some(proto::CheckpointScope::All.into()),
            name: Some("base".into()),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let mut second = admin.clone();
    let (a, b) = tokio::join!(
        admin.wait_for_checkpoint(reference.clone()),
        second.wait_for_checkpoint(reference.clone())
    );
    let checkpoint = a.unwrap().into_inner();
    assert_eq!(checkpoint, b.unwrap().into_inner());
    assert_eq!(checkpoint.checkpoint.as_ref(), Some(&reference));
    let copy = admin
        .create_checkpoint(proto::CreateCheckpointRequest {
            scope: Some(proto::CheckpointScope::Durable.into()),
            source: Some(reference.clone()),
            lifetime_millis: Some(60_000),
            name: Some("copy".into()),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(copy.manifest_id, checkpoint.manifest_id);
    assert_ne!(copy.checkpoint, checkpoint.checkpoint);
    let copy_reference = copy.checkpoint.clone().unwrap();
    drop(second);
    drop(client);
    server.stop().await;
    let (mut server, client) = TestServer::with_store(store).await;
    let admin = &mut server.admin;
    assert_eq!(
        admin
            .wait_for_checkpoint(reference)
            .await
            .unwrap()
            .into_inner(),
        checkpoint
    );
    assert_eq!(
        admin
            .wait_for_checkpoint(copy_reference)
            .await
            .unwrap()
            .into_inner(),
        copy
    );
    assert_eq!(
        admin
            .wait_for_checkpoint(proto::CheckpointRef {
                id: Some(uuid::Uuid::new_v4().to_string())
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    drop(client);
    server.stop().await;
}
