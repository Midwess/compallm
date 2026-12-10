use hero::cancellation::{CancellationToken, FutureExtension};
use sec::{
    Components, Mut, Read, Res, World, entity::Entities, orchestrator, orchestrator::Orchestrator,
    tasks::uring_task::UringRuntime,
};
use std::{cell::Cell, io, os::unix::net, pin::pin, rc::Rc, thread, time::Duration};
use tokio::sync::oneshot;
use tokio_uring::net::UnixStream;

#[derive(PartialEq)]
enum Event {
    Ready,
    Other,
    Finished,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Reading,
    Read,
    Finished,
    Verified,
}

#[derive(Default)]
struct Request {
    socket: Option<UnixStream>,
    waiting: Option<oneshot::Sender<()>>,
    read_finished: Option<oneshot::Sender<()>>,
    steps: Vec<Step>,
    dropped: Rc<Cell<bool>>,
    worker: Option<thread::ThreadId>,
}

struct ExpectedByte(u8);

fn world() -> World {
    let mut world = World::default();
    world.insert_resource(ExpectedByte(42));
    world
}

fn entity(request: Request) -> Components {
    let mut components = Components::default();
    components.insert_bundle((true, request));
    components
}

struct MarkDropped(Rc<Cell<bool>>);

impl Drop for MarkDropped {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

async fn observe(components: &mut Components) -> io::Result<Option<Event>> {
    Ok(std::mem::take(&mut *components.write::<bool>()?).then_some(Event::Ready))
}

async fn read(mut request: Mut<'_, Request>, expected: Res<'_, ExpectedByte>) -> io::Result<()> {
    let _drop = MarkDropped(Rc::clone(&request.dropped));
    request.worker = Some(thread::current().id());
    request.steps.push(Step::Reading);
    let waiting = request.waiting.take();
    if let Some(socket) = &request.socket {
        let mut read = pin!(socket.read(vec![0; 1]));
        assert!(futures_util::poll!(read.as_mut()).is_pending());
        waiting.unwrap().send(()).unwrap();
        let (count, bytes) = read.await;
        match (count?, bytes.as_slice()) {
            (1, [byte]) if *byte == expected.0 => {}
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    assert_eq!(request.worker, Some(thread::current().id()));
    request.steps.push(Step::Read);
    if let Some(finished) = request.read_finished.take() {
        finished.send(()).unwrap();
    }
    Ok(())
}

async fn finish(mut request: Mut<'_, Request>) -> io::Result<()> {
    assert_eq!(request.steps.last(), Some(&Step::Read));
    request.steps.push(Step::Finished);
    Ok(())
}

#[test]
fn another_entity_finishes_while_an_ordered_handler_awaits_ring_io() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let dispatcher = Orchestrator::new(orchestrator! {
                on Event::Ready {
                    async read;
                    async finish;
                }
            })?;
            let world = world();
            let worker = thread::current().id();
            let (reader, writer) = net::UnixStream::pair()?;
            let (waiting, ready) = oneshot::channel();
            let mut entities = Entities::default();
            let slow = entities.spawn(entity(Request {
                socket: Some(UnixStream::from_std(reader)),
                waiting: Some(waiting),
                ..Request::default()
            }));
            let fast = entities.spawn(entity(Request::default()));
            let [slow, fast] = entities.get_disjoint_mut([slow, fast]).unwrap();
            let slow_run = dispatcher.run(slow, &world, observe);
            let fast_run = async {
                ready.await?;
                dispatcher.run(fast, &world, observe).await?;
                let fast = fast.read::<Request>()?;
                assert_eq!(fast.steps, [Step::Reading, Step::Read, Step::Finished]);
                assert_eq!(fast.worker, Some(worker));
                UnixStream::from_std(writer).write_all(vec![42]).await.0?;
                Ok::<(), anyhow::Error>(())
            };
            let (slow_result, fast_result) = tokio::join!(slow_run, fast_run);
            fast_result?;
            slow_result?;
            let slow = slow.read::<Request>()?;
            assert_eq!(slow.steps, [Step::Reading, Step::Read, Step::Finished]);
            assert_eq!(slow.worker, Some(worker));
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("ordered ring dispatch deadline")
    })
}

#[test]
fn dropping_dispatch_releases_entity_state_and_skips_the_next_handler() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
        let dispatcher = Orchestrator::new(orchestrator! {
            on Event::Ready {
                parallel {
                    async read;
                    async finish;
                }
            }
        })?;
        let world = world();
        let (reader, _writer) = net::UnixStream::pair()?;
        let (waiting, ready) = oneshot::channel();
        let mut slow = entity(Request {
            socket: Some(UnixStream::from_std(reader)),
            waiting: Some(waiting),
            ..Request::default()
        });
        let mut fast = entity(Request::default());

        tokio::select! {
            result = dispatcher.run(&mut slow, &world, observe) => panic!("slow entity completed: {result:?}"),
            result = ready => result?,
        }
        let slow = slow.write::<Request>()?;
        assert!(slow.dropped.get());
        assert_eq!(slow.steps, [Step::Reading]);
        dispatcher.run(&mut fast, &world, observe).await?;
        let fast = fast.read::<Request>()?;
        assert_eq!(fast.steps, [Step::Reading, Step::Read, Step::Finished]);
        assert_eq!(fast.worker, slow.worker);
        Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("ordered cancellation deadline")
    })
}

#[tokio::test]
async fn a_handler_error_stops_the_event_chain() -> io::Result<()> {
    let dispatcher = Orchestrator::new(orchestrator! {
        on Event::Ready {
            async fail;
            async finish;
        }
    })?;
    let mut request = entity(Request::default());
    let result = dispatcher
        .dispatch(&Event::Ready, &mut request, &world())
        .await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert!(request.read::<Request>()?.steps.is_empty());
    Ok(())
}

async fn fail() -> io::Result<()> {
    Err(io::ErrorKind::InvalidData.into())
}

#[tokio::test]
async fn flat_dispatch_preserves_event_blocks_and_parallel_barriers() -> io::Result<()> {
    struct Count(usize);

    async fn increment(mut count: Mut<'_, Count>) -> io::Result<()> {
        count.0 += 1;
        Ok(())
    }

    async fn after_group(mut count: Mut<'_, Count>) -> io::Result<()> {
        assert_eq!(count.0, 2);
        count.0 *= 10;
        Ok(())
    }

    let dispatcher = Orchestrator::new(orchestrator! {
        on Event::Ready {
            parallel {
                async increment;
                parallel {
                    async increment;
                }
            }
            async after_group;
        }
        on Event::Other {
            async fail;
        }
        on Event::Ready {
            async increment;
        }
    })?;
    let mut components = Components::default();
    components.insert(Count(0));
    dispatcher
        .dispatch(&Event::Ready, &mut components, &World::default())
        .await?;
    assert_eq!(components.read::<Count>()?.0, 21);
    Ok(())
}

struct RouteNotice {
    started: Cell<Option<oneshot::Sender<()>>>,
    release: Cell<Option<oneshot::Receiver<()>>>,
    finished: Cell<bool>,
}

async fn route(notice: Read<'_, RouteNotice>) -> io::Result<()> {
    notice.started.take().unwrap().send(()).unwrap();
    notice.release.take().unwrap().await.unwrap();
    notice.finished.set(true);
    Ok(())
}

async fn finish_after_route(
    request: Mut<'_, Request>,
    route: Mut<'_, RouteNotice>,
) -> io::Result<()> {
    assert!(route.finished.get());
    finish(request).await?;
    Ok(())
}

#[test]
fn a_waiting_member_does_not_block_compatible_work() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let dispatcher = Orchestrator::new(orchestrator! {
                on Event::Ready {
                    parallel {
                        parallel {
                            async read;
                            async finish_after_route;
                        }
                        async route;
                    }
                }
            })?;
            let (reader, writer) = net::UnixStream::pair()?;
            let (waiting, wait_for_read) = oneshot::channel();
            let (finished, wait_for_read_finish) = oneshot::channel();
            let (routing, wait_for_route) = oneshot::channel();
            let (release_route, wait_for_route_release) = oneshot::channel();
            let mut request = entity(Request {
                socket: Some(UnixStream::from_std(reader)),
                waiting: Some(waiting),
                read_finished: Some(finished),
                ..Request::default()
            });
            request.insert(RouteNotice {
                started: Cell::new(Some(routing)),
                release: Cell::new(Some(wait_for_route_release)),
                finished: Cell::new(false),
            });
            let world = world();
            let dispatch = dispatcher.dispatch(&Event::Ready, &mut request, &world);
            let release = async {
                wait_for_read.await?;
                wait_for_route.await?;
                UnixStream::from_std(writer).write_all(vec![42]).await.0?;
                wait_for_read_finish.await?;
                release_route.send(()).unwrap();
                Ok::<_, anyhow::Error>(())
            };
            let (dispatched, released) = tokio::join!(dispatch, release);
            dispatched?;
            released?;
            assert_eq!(
                request.read::<Request>()?.steps,
                [Step::Reading, Step::Read, Step::Finished]
            );
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("parallel dispatch deadline")
    })
}

#[test]
fn a_handler_cannot_request_read_and_mut_for_the_same_component() {
    async fn conflicting(_: Read<'_, Request>, _: Mut<'_, Request>) -> io::Result<()> {
        Ok(())
    }
    let result = Orchestrator::new(orchestrator! {
        on Event::Ready {
            async conflicting;
        }
    });
    assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
}

#[test]
fn replacing_a_packed_component_drops_only_the_replaced_value() -> io::Result<()> {
    struct CountDrop(Rc<Cell<usize>>);
    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let drops = Rc::new(Cell::new(0));
    let mut components = Components::default();
    components.insert_bundle((CountDrop(Rc::clone(&drops)), String::from("route")));
    components.insert(CountDrop(Rc::clone(&drops)));
    assert_eq!(drops.get(), 1);
    assert_eq!(components.read::<String>()?.as_str(), "route");
    drop(components);
    assert_eq!(drops.get(), 2);
    Ok(())
}

#[test]
fn emitted_events_overlap_io_and_wait_for_conflicting_borrows() -> anyhow::Result<()> {
    #[sec::stream_events]
    async fn read_and_emit(
        request: Mut<'_, Request>,
        expected: Res<'_, ExpectedByte>,
    ) -> io::Result<Option<Event>> {
        yield_event!(Event::Other);
        read(request, expected).await?;
        Ok(Some(Event::Finished))
    }

    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let schedule = Orchestrator::new(orchestrator! {
                on Event::Ready {
                    async read_and_emit;
                }
                on Event::Other {
                    parallel {
                        async finish;
                        async route;
                    }
                }
                on Event::Finished {
                    async verify;
                }
            })?;
            let (reader, writer) = net::UnixStream::pair()?;
            let (waiting, wait_for_read) = oneshot::channel();
            let (routing, wait_for_route) = oneshot::channel();
            let (release_route, wait_for_route_release) = oneshot::channel();
            let mut components = entity(Request {
                socket: Some(UnixStream::from_std(reader)),
                waiting: Some(waiting),
                ..Request::default()
            });
            components.insert(RouteNotice {
                started: Cell::new(Some(routing)),
                release: Cell::new(Some(wait_for_route_release)),
                finished: Cell::new(false),
            });
            let world = world();
            let dispatch = schedule.dispatch(&Event::Ready, &mut components, &world);
            let release = async {
                wait_for_read.await?;
                wait_for_route.await?;
                release_route.send(()).unwrap();
                UnixStream::from_std(writer).write_all(vec![42]).await.0?;
                Ok::<_, anyhow::Error>(())
            };
            let (dispatched, released) = tokio::join!(dispatch, release);
            dispatched?;
            released?;
            assert_eq!(
                components.read::<Request>()?.steps,
                [Step::Reading, Step::Read, Step::Finished, Step::Verified]
            );
            schedule
                .dispatch(&Event::Finished, &mut components, &world)
                .await?;
            assert_eq!(
                components
                    .read::<Request>()?
                    .steps
                    .iter()
                    .filter(|step| **step == Step::Verified)
                    .count(),
                2
            );
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("overlapping event deadline")
    })
}

async fn verify(mut request: Mut<'_, Request>) -> io::Result<()> {
    assert!(request.steps.contains(&Step::Read));
    request.steps.push(Step::Verified);
    Ok(())
}

#[tokio::test]
async fn yielded_events_wait_once_the_live_event_limit_is_reached() -> anyhow::Result<()> {
    #[sec::stream_events]
    async fn emit_and_suspend(started: Res<'_, Cell<usize>>) -> io::Result<()> {
        started.set(started.get() + 1);
        yield_event!(Event::Ready);
        std::future::pending().await
    }

    let schedule = Orchestrator::new(orchestrator! {
        on Event::Ready { async emit_and_suspend; }
    })?;
    let mut world = World::default();
    world.insert_resource(Cell::new(0_usize));
    let mut components = Components::default();
    let mut dispatch = pin!(schedule.dispatch(&Event::Ready, &mut components, &world));
    for _ in 0..16 {
        assert!(futures_util::poll!(dispatch.as_mut()).is_pending());
    }
    assert_eq!(world.resource::<Cell<usize>>()?.get(), 64);
    Ok(())
}

#[tokio::test]
async fn follow_ups_beyond_the_live_event_limit_wait_for_free_slots() -> anyhow::Result<()> {
    struct Forwarded(usize);

    #[sec::stream_events]
    async fn burst() -> io::Result<()> {
        for _ in 0..200 {
            yield_event!(Event::Other);
        }
        Ok(())
    }

    async fn forward(mut forwarded: Mut<'_, Forwarded>) -> io::Result<()> {
        tokio::task::yield_now().await;
        forwarded.0 += 1;
        Ok(())
    }

    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let schedule = Orchestrator::new(orchestrator! {
        on Event::Ready { async burst; }
        on Event::Other { async forward; }
    })?;
    let mut components = Components::default();
    components.insert(Forwarded(0));
    schedule
        .dispatch(&Event::Ready, &mut components, &World::default())
        .with_cancel(&deadline)
        .await
        .expect("follow-up backlog deadline")?;
    assert_eq!(components.read::<Forwarded>()?.0, 200);
    Ok(())
}

#[tokio::test]
async fn follow_ups_waiting_on_their_emitter_report_a_deadlock() -> anyhow::Result<()> {
    struct Held(usize);

    #[sec::stream_events]
    async fn hold_and_emit(mut held: Mut<'_, Held>) -> io::Result<()> {
        loop {
            held.0 += 1;
            yield_event!(Event::Other);
        }
    }

    async fn use_held(mut held: Mut<'_, Held>) -> io::Result<()> {
        held.0 += 1;
        Ok(())
    }

    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let schedule = Orchestrator::new(orchestrator! {
        on Event::Ready { async hold_and_emit; }
        on Event::Other { async use_held; }
    })?;
    let mut components = Components::default();
    components.insert(Held(0));
    let result = schedule
        .dispatch(&Event::Ready, &mut components, &World::default())
        .with_cancel(&deadline)
        .await
        .expect("deadlock detection deadline");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Deadlock);
    Ok(())
}

#[tokio::test]
async fn yield_admits_a_compatible_handler_before_resuming_the_sender() -> io::Result<()> {
    use sec::orchestrator::HandlerPolling;
    #[sec::stream_events]
    async fn sender(observed: Res<'_, Cell<bool>>) -> io::Result<()> {
        yield_event!(Event::Other);
        assert!(observed.get());
        Ok(())
    }

    async fn receiver(observed: Res<'_, Cell<bool>>) -> io::Result<()> {
        observed.set(true);
        Ok(())
    }

    let schedule = Orchestrator::new(orchestrator! {
        on Event::Ready { async sender; }
        on Event::Other { async receiver; }
    })?;
    for polling in [
        HandlerPolling::Auto,
        HandlerPolling::Scan,
        HandlerPolling::Growable,
        HandlerPolling::Bounded,
    ] {
        let mut world = World::default();
        world.insert_resource(Cell::new(false));
        schedule
            .dispatch_with_polling(&Event::Ready, &mut Components::default(), &world, polling)
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn promotion_keeps_all_suspended_handlers_wakeable() -> anyhow::Result<()> {
    struct Gates {
        pending: std::cell::RefCell<Vec<oneshot::Receiver<()>>>,
        started: Cell<usize>,
        finished: Cell<usize>,
    }

    async fn wait(gates: Res<'_, Gates>) -> io::Result<()> {
        let mut gate = gates.pending.borrow_mut().pop().unwrap();
        gates.started.set(gates.started.get() + 1);
        (&mut gate).await.map_err(io::Error::other)?;
        gates.finished.set(gates.finished.get() + 1);
        Ok(())
    }

    let schedule = Orchestrator::new(orchestrator! {
        on Event::Ready {
            parallel {
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
                async wait; async wait; async wait; async wait;
            }
        }
    })?;
    let (senders, receivers) = (0..32).map(|_| oneshot::channel()).unzip();
    let mut world = World::default();
    world.insert_resource(Gates {
        pending: std::cell::RefCell::new(receivers),
        started: Cell::new(0),
        finished: Cell::new(0),
    });
    let gates = world.resource::<Gates>()?;
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let mut components = Components::default();
    let mut dispatch = pin!(schedule.dispatch(&Event::Ready, &mut components, &world));
    assert!(futures_util::poll!(dispatch.as_mut()).is_pending());
    assert_eq!(gates.started.get(), 32);
    assert!(futures_util::poll!(dispatch.as_mut()).is_pending());
    for (index, sender) in Vec::<oneshot::Sender<()>>::into_iter(senders).enumerate() {
        sender.send(()).unwrap();
        if index != 31 {
            assert!(futures_util::poll!(dispatch.as_mut()).is_pending());
            assert_eq!(gates.finished.get(), index + 1);
        }
    }
    dispatch
        .with_cancel(&deadline)
        .await
        .expect("promoted dispatch deadline")?;
    assert_eq!(gates.finished.get(), 32);
    Ok(())
}
