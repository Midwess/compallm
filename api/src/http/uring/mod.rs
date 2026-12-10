mod http_connections;
mod request_target;
pub(super) mod tcp_stream;

use super::frontend::Frontend;
use axum::Router as AxumRouter;
use futures_util::{StreamExt, stream::FuturesUnordered};
use hero::cancellation::{CancellationToken, FutureExtension};
use http_connections::HttpConnections;
use router::connection::{ConnectionStorage, RingBuffers};
use sea_orm::DatabaseConnection;
use socket2::SockRef;
use std::{
    cell::RefCell,
    future::Future,
    io,
    net::{Shutdown, SocketAddr, TcpListener as StdListener},
    pin::pin,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, task::JoinSet};
use tokio_uring::{
    Runtime,
    net::{TcpListener, TcpStream},
};

struct Listener {
    socket: StdListener,
    stop: CancellationToken,
}

impl Listener {
    fn stop(&self) {
        self.stop.cancel();
        let _ = SockRef::from(&self.socket).shutdown(Shutdown::Both);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Serves the API, SEC Router, and Portal from one public listening socket.
pub async fn serve(
    listener: StdListener,
    app: AxumRouter,
    frontend: Frontend,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    listener.set_nonblocking(false)?;
    SockRef::from(&listener).set_tcp_nodelay(true)?;
    let listener = Listener {
        socket: listener,
        stop: CancellationToken::current_or_new().child_token(),
    };
    let mut workers = FuturesUnordered::new();
    let count = thread::available_parallelism().map_or(1, usize::from);
    let mut startup_error = None;
    for index in 0..count {
        let worker = listener.socket.try_clone().and_then(|socket| {
            let (done, result) = oneshot::channel();
            let (app, frontend, stop) =
                (app.clone(), frontend.clone(), listener.stop.child_token());
            let database = database.clone();
            thread::Builder::new()
                .name(format!("HTTP ring ({index})"))
                .spawn(move || {
                    let result =
                        run_worker(socket, app, frontend, database, llm_verification_key, stop);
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
                    _ => io::Error::other("HTTP ring worker stopped unexpectedly"),
                });
            }
        }
    }
    listener.stop();
    while let Some(result) = workers.next().await {
        let result = result.unwrap_or_else(|_| Err(io::Error::other("HTTP ring worker panicked")));
        if let Err(error) = result {
            failure.get_or_insert(error);
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn run_worker(
    socket: StdListener,
    app: AxumRouter,
    frontend: Frontend,
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    stop: CancellationToken,
) -> io::Result<()> {
    let listener = TcpListener::from_std(socket);

    Runtime::new(&tokio_uring::builder())?.block_on(async {
        let buffers = match RingBuffers::register() {
            Ok(buffers) => buffers,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::OutOfMemory | io::ErrorKind::PermissionDenied
                ) =>
            {
                tracing::warn!(%error, "Could not register HTTP ring buffers, using worker-local buffers");
                RingBuffers::default()
            }
            Err(error) => return Err(error),
        };
        let storage = ConnectionStorage::new(buffers.clone());
        let worker = Rc::new(Worker {
            http: HttpConnections::new(app, frontend, buffers.clone(), stop.clone()),
            router: router::Router::new(database, llm_verification_key),
            storage,
            buffers,
            deadline: RefCell::new(None),
            stop,
        });
        let mut connections = JoinSet::new();
        let mut pending = pin!(accept(&listener, &worker.stop));
        loop {
            tokio::select! {
                biased;
                _ = worker.stop.cancelled() => {
                    // Finish the accept so a socket returned at shutdown is closed.
                    let _ = pending.await;
                    break;
                }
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
    buffers: RingBuffers,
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
        let inspected = request_target::inspect(socket, &self.buffers)
            .with_cancel(&deadline)
            .await;
        let Ok(Ok(inspected)) = inspected else {
            return;
        };
        match inspected {
            request_target::Target::Llm {
                socket,
                prefix,
                body_start,
                method,
                url,
                headers,
            } => {
                let connection = self.storage.open(
                    socket,
                    peer,
                    method,
                    url,
                    headers,
                    &prefix.as_ref()[body_start..],
                );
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
                if let Err(error) = self
                    .http
                    .serve(socket, peer, prefix, self.buffers.clone())
                    .await
                {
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
