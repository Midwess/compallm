mod http_connections;
mod request_target;

use axum::Router as AxumRouter;
use futures_util::{StreamExt, stream::FuturesUnordered};
use hero::cancellation::{CancellationToken, FutureExtension};
use http_connections::HttpConnections;
use router::connection::ConnectionStorage;
use sea_orm::DatabaseConnection;
use std::{
    cell::RefCell,
    future::Future,
    io,
    net::{SocketAddr, TcpListener as StdListener},
    pin::pin,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    runtime,
    sync::oneshot,
    task::{JoinSet, LocalSet},
};
use vanguard_sdk::VanguardListener;

struct Listener {
    socket: StdListener,
    stop: CancellationToken,
}

impl Listener {
    fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Serves the API and LLM router from one public listening socket.
pub async fn serve(
    listener: TcpListener,
    app: AxumRouter,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let listener = Listener {
        socket: listener.into_std()?,
        stop: CancellationToken::current_or_new().child_token(),
    };
    let mut workers = FuturesUnordered::new();
    let count = thread::available_parallelism().map_or(1, usize::from);
    let mut startup_error = None;
    for index in 0..count {
        let worker = listener.socket.try_clone().and_then(|socket| {
            let (done, result) = oneshot::channel();
            let (app, stop) = (app.clone(), listener.stop.child_token());
            let database = database.clone();
            thread::Builder::new()
                .name(format!("HTTP worker ({index})"))
                .spawn(move || {
                    let result = run_worker(socket, app, database, llm_verification_key, stop);
                    let _ = done.send(result);
                })?;
            Ok(result)
        });
        match worker {
            Ok(worker) => workers.push(worker),
            Err(error) => {
                startup_error = Some(error);
                break;
            }
        }
    }

    let mut failure = startup_error;
    if failure.is_none() {
        tokio::select! {
            _ = shutdown => {}
            _ = listener.stop.cancelled() => {}
            result = workers.next() => {
                failure = Some(match result.transpose() {
                    Ok(Some(Err(error))) => error,
                    _ => io::Error::other("HTTP worker stopped unexpectedly"),
                });
            }
        }
    }
    listener.stop();
    while let Some(result) = workers.next().await {
        let result = result.unwrap_or_else(|_| Err(io::Error::other("HTTP worker panicked")));
        if let Err(error) = result {
            failure.get_or_insert(error);
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Serves API and LLM traffic from connections authenticated by Vanguard.
pub async fn serve_vanguard(
    listener: VanguardListener,
    app: AxumRouter,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let stop = CancellationToken::current_or_new().child_token();
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let runtime = runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(run_vanguard_worker(
            listener,
            app,
            database,
            llm_verification_key,
            worker_stop,
        ))
    });
    tokio::pin!(worker);
    tokio::select! {
        _ = shutdown => {
            stop.cancel();
            (&mut worker).await.map_err(|error| io::Error::other(error.to_string()))?
        }
        result = &mut worker => result.map_err(|error| io::Error::other(error.to_string()))?,
    }
}

fn run_vanguard_worker(
    mut listener: VanguardListener,
    app: AxumRouter,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    stop: CancellationToken,
) -> impl Future<Output = io::Result<()>> {
    async move {
        let worker = Rc::new(Worker {
            http: HttpConnections::api_only(app, stop.clone()),
            router: router::Router::new(database, llm_verification_key),
            storage: ConnectionStorage::default(),
            deadline: RefCell::new(None),
            stop: stop.clone(),
        });
        let local = LocalSet::new();
        local
            .run_until(async move {
                let mut connections = JoinSet::new();
                loop {
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        finished = connections.join_next(), if !connections.is_empty() => log_connection(finished),
                        accepted = listener.accept() => {
                            let (stream, _) = accepted?;
                            let (socket, _) = stream.into_inner();
                            let peer = socket.peer_addr()?;
                            connections.spawn_local(Rc::clone(&worker).serve(socket, peer));
                        }
                    }
                }
                while let Some(result) = connections.join_next().await {
                    log_connection(Some(result));
                }
                Ok(())
            })
            .await
    }
}

fn run_worker(
    socket: StdListener,
    app: AxumRouter,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    stop: CancellationToken,
) -> io::Result<()> {
    let runtime = runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    LocalSet::new().block_on(&runtime, async {
        let listener = TcpListener::from_std(socket)?;
        let worker = Rc::new(Worker {
            http: HttpConnections::api_only(app, stop.clone()),
            router: router::Router::new(database, llm_verification_key),
            storage: ConnectionStorage::default(),
            deadline: RefCell::new(None),
            stop,
        });
        let mut connections = JoinSet::new();
        let mut pending = pin!(accept(&listener, &worker.stop));
        loop {
            tokio::select! {
                biased;
                _ = worker.stop.cancelled() => break,
                finished = connections.join_next(), if !connections.is_empty() => {
                    log_connection(finished);
                }
                accepted = &mut pending => {
                    let (socket, peer) = match accepted {
                        Ok(accepted) => accepted,
                        Err(_) if worker.stop.is_cancelled() => break,
                        Err(error) => return Err(error),
                    };
                    pending.set(accept(&listener, &worker.stop));
                    connections.spawn_local(Rc::clone(&worker).serve(socket, peer));
                }
            }
        }
        while let Some(result) = connections.join_next().await {
            log_connection(Some(result));
        }
        Ok(())
    })
}

fn log_connection(result: Option<Result<(), tokio::task::JoinError>>) {
    if let Some(Err(error)) = result {
        tracing::error!(%error, "HTTP connection task failed");
    }
}

struct Worker {
    http: HttpConnections,
    router: router::Router,
    storage: ConnectionStorage,
    deadline: RefCell<Option<HeaderDeadline>>,
    stop: CancellationToken,
}

struct HeaderDeadline {
    token: Rc<CancellationToken>,
    renew_at: Instant,
}

impl Worker {
    // Share a timer among connections admitted within a one-second window.
    fn header_deadline(&self) -> Rc<CancellationToken> {
        let now = Instant::now();
        let mut deadline = self.deadline.borrow_mut();
        if let Some(active) = &*deadline
            && now < active.renew_at
        {
            return Rc::clone(&active.token);
        }
        let token = Rc::new(self.stop.child_timeout(Duration::from_secs(31)));
        *deadline = Some(HeaderDeadline {
            token: Rc::clone(&token),
            renew_at: now + Duration::from_secs(1),
        });
        token
    }

    async fn serve(self: Rc<Self>, socket: TcpStream, peer: SocketAddr) {
        let deadline = self.header_deadline();
        if let Err(error) = socket.set_nodelay(true) {
            tracing::debug!(%error, "Could not set TCP_NODELAY");
        }
        let inspected = request_target::inspect(socket).with_cancel(&deadline).await;
        let Ok(Ok(inspected)) = inspected else {
            return;
        };
        match inspected {
            request_target::Target::Llm {
                socket,
                prefix,
                method,
                url,
                headers,
            } => {
                let connection = self
                    .storage
                    .open(socket, peer, method, url, headers, &prefix);
                drop(prefix);
                if let Ok(Err(error)) = self
                    .router
                    .on_connection(connection)
                    .with_cancel(&deadline)
                    .await
                {
                    tracing::debug!(%error, "LLM connection ended");
                }
            }
            request_target::Target::Http(socket, prefix) => {
                drop(deadline);
                if let Err(error) = self.http.serve(socket, peer, prefix).await {
                    tracing::debug!(%error, "HTTP connection ended");
                }
            }
        }
    }
}

async fn accept(
    listener: &TcpListener,
    stop: &CancellationToken,
) -> io::Result<(TcpStream, SocketAddr)> {
    loop {
        if stop.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match listener.accept().await {
            Err(error) if !stop.is_cancelled() => {
                tracing::debug!(%error, "HTTP accept failed");
                let _ = tokio::time::sleep(Duration::from_secs(1))
                    .with_cancel(stop)
                    .await;
            }
            result => return result,
        }
    }
}
