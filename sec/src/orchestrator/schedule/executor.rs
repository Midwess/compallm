use super::super::{
    World,
    future_storage::{FutureStorage, HandlerUpdate, StoredFuture},
    state::ComponentValues,
};
use super::buffered::{BUFFER_THRESHOLD, EmittingSet, HandlerPolling, Outcome};
use super::{
    events::{EventBlocks, EventMatcher},
    scratch::{Scratch, ScratchPool, give_back, lend},
    system_schedule::{SystemBits, SystemSchedule},
};
use smallvec::SmallVec;
use std::{
    any::Any,
    future::poll_fn,
    io,
    ops::Range,
    task::{Context, Poll},
};

const ROUNDS_PER_POLL: usize = 16;
const MAX_IN_FLIGHT_EVENTS: usize = 64;
/// Running handlers kept inline. Schedules that can exceed it lend grown storage instead.
const RUNNING_INLINE: usize = 2;

pub(super) async fn run(
    schedule: &SystemSchedule,
    event: &dyn Any,
    components: &ComponentValues,
    world: &World,
    storage: &mut FutureStorage,
    scratch: &ScratchPool,
    polling: HandlerPolling,
) -> io::Result<()> {
    let events = EventMatcher::new(&schedule.events);
    let Some(blocks) = events.matching_blocks(event) else {
        return Ok(());
    };

    let can_emit = blocks.iter().any(|&index| schedule.events[index].can_emit);
    storage.prepare(can_emit);
    if !can_emit {
        // Single-handler steps await their stored handler directly. Only parallel
        // groups build a nested future, so the common path copies no extra state.
        for &block in &blocks {
            for step in &schedule.events[block].steps {
                storage.reset();
                if step.len() == 1 {
                    schedule.systems[step.start]
                        .run(components, world, events, storage)
                        .await?;
                } else {
                    super::single_event::run_group(
                        schedule,
                        step.clone(),
                        components,
                        world,
                        events,
                        storage,
                        polling,
                    )
                    .await?;
                }
            }
        }
        return Ok(());
    }

    let mut lease = scratch.lease();
    run_emitting(
        schedule, blocks, components, world, storage, &mut lease, events, polling,
    )
    .await
}

/// Runs an event whose handlers can emit follow-up events.
///
/// The executor's vectors live in leased scratch rather than in this future, which
/// keeps every dispatch future small and lets wide schedules reuse grown buffers.
async fn run_emitting<'a>(
    schedule: &'a SystemSchedule,
    blocks: EventBlocks,
    components: &'a ComponentValues,
    world: &'a World,
    storage: &'a FutureStorage,
    scratch: &'a mut Scratch,
    events: EventMatcher<'a>,
    polling: HandlerPolling,
) -> io::Result<()> {
    let systems = schedule.systems.len();
    let Scratch {
        invocations,
        handlers,
        counts,
        running,
        released,
    } = scratch;
    invocations.clear();
    invocations.push(Some(Invocation::new(blocks, schedule)));
    counts.clear();
    counts.resize(systems, 0);
    running.reset(systems);
    released.reset(systems);
    // A handler that yields keeps running beside the group it triggers, so any
    // parallel step can exceed the inline capacity.
    let wide = schedule.widest_step >= RUNNING_INLINE;
    let mut execution = Execution {
        invocations,
        handlers: Handlers {
            schedule,
            components,
            world,
            storage,
            events,
            running: if wide {
                lend(handlers)
            } else {
                SmallVec::new()
            },
            polling,
            buffered: match polling {
                HandlerPolling::Growable | HandlerPolling::Bounded => {
                    Some(Box::new(EmittingSet::new(polling, schedule.widest_step)))
                }
                HandlerPolling::Auto | HandlerPolling::Scan => None,
            },
            running_systems: running,
            running_counts: counts,
            released,
            has_yielded: false,
        },
    };
    let result = poll_fn(|cx| {
        let result = execution.poll(cx);
        if result.is_pending()
            && let Some(buffered) = &mut execution.handlers.buffered
        {
            buffered.resume(cx);
        }
        result
    })
    .await;
    if wide {
        give_back(handlers, execution.handlers.running);
    }
    result
}

pub(super) struct Invocation {
    blocks: EventBlocks,
    block: usize,
    step: usize,
    next: Range<usize>,
    blocked: SmallVec<[usize; 2]>,
    pending: usize,
}

impl Invocation {
    fn new(blocks: EventBlocks, schedule: &SystemSchedule) -> Self {
        let next = schedule.events[blocks[0]].steps[0].clone();
        Self {
            blocks,
            block: 0,
            step: 0,
            next,
            blocked: SmallVec::new(),
            pending: 0,
        }
    }

    fn advance(&mut self, schedule: &SystemSchedule) -> bool {
        self.step += 1;
        if self.step == schedule.events[self.blocks[self.block]].steps.len() {
            self.block += 1;
            self.step = 0;
        }
        let Some(&block) = self.blocks.get(self.block) else {
            return false;
        };
        self.next = schedule.events[block].steps[self.step].clone();
        true
    }
}

pub(super) struct Running<'a> {
    pub(super) future: StoredFuture<'a>,
    pub(super) invocation: usize,
    pub(super) system: usize,
    yielded: bool,
}

struct Execution<'a> {
    invocations: &'a mut Invocations,
    handlers: Handlers<'a>,
}

struct Handlers<'a> {
    schedule: &'a SystemSchedule,
    components: &'a ComponentValues,
    world: &'a World,
    storage: &'a FutureStorage,
    events: EventMatcher<'a>,
    running: SmallVec<[Running<'a>; RUNNING_INLINE]>,
    buffered: Option<Box<EmittingSet<'a>>>,
    polling: HandlerPolling,
    running_systems: &'a mut SystemBits,
    running_counts: &'a mut [usize],
    released: &'a mut SystemBits,
    has_yielded: bool,
}

pub(super) type Invocations = Vec<Option<Invocation>>;
type FollowUps = [Option<EventBlocks>; 2];

fn admit_events(
    invocations: &mut Invocations,
    schedule: &SystemSchedule,
    follow_ups: FollowUps,
) -> io::Result<()> {
    for blocks in follow_ups.into_iter().flatten() {
        let invocation = Invocation::new(blocks, schedule);
        if let Some(free) = invocations.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(invocation);
        } else {
            if invocations.len() == MAX_IN_FLIGHT_EVENTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "too many in-flight entity events",
                ));
            }
            invocations.push(Some(invocation));
        }
    }
    Ok(())
}

impl Execution<'_> {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let handlers = &mut self.handlers;
        handlers.poll_running(self.invocations, cx)?;

        for _ in 0..ROUNDS_PER_POLL {
            let mut advanced = false;
            let mut emitted = false;
            let mut index = 0;
            while index < self.invocations.len() {
                let slot = &mut self.invocations[index];
                let Some(invocation) = slot.as_mut() else {
                    index += 1;
                    continue;
                };
                for _ in 0..ROUNDS_PER_POLL {
                    let follow_ups = handlers.admit(index, invocation, cx)?;
                    let has_follow_up = follow_ups.iter().any(Option::is_some);
                    let finished = invocation.pending == 0
                        && invocation.blocked.is_empty()
                        && invocation.next.is_empty();
                    let mut done = false;
                    if finished {
                        advanced = true;
                        done = !invocation.advance(handlers.schedule);
                    }
                    if has_follow_up || done || !finished {
                        if done {
                            *slot = None;
                        }
                        if has_follow_up {
                            admit_events(self.invocations, handlers.schedule, follow_ups)?;
                            emitted = true;
                        }
                        break;
                    }
                }
                index += 1;
            }
            if !emitted {
                handlers.released.clear();
                if handlers.has_yielded {
                    handlers.has_yielded = false;
                    handlers.poll_scan(self.invocations, cx, true)?;
                    continue;
                }
            }
            if self.invocations.iter().all(Option::is_none) {
                return Poll::Ready(Ok(()));
            }
            if !advanced && !emitted {
                return Poll::Pending;
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

impl Handlers<'_> {
    fn poll_running(
        &mut self,
        invocations: &mut Invocations,
        cx: &mut Context<'_>,
    ) -> io::Result<()> {
        if self.buffered.is_some() {
            return self.poll_buffered(invocations, cx);
        }

        self.poll_scan(invocations, cx, false)
    }

    fn poll_scan(
        &mut self,
        invocations: &mut Invocations,
        cx: &mut Context<'_>,
        yielded_only: bool,
    ) -> io::Result<()> {
        let mut index = 0;
        while index < self.running.len() {
            if self.running[index].yielded != yielded_only {
                index += 1;
                continue;
            }
            self.running[index].yielded = false;
            match self.running[index].future.poll_handler(cx) {
                Poll::Ready(HandlerUpdate::Complete { result, yielded }) => {
                    let Running {
                        future,
                        invocation,
                        system,
                        ..
                    } = self.running.swap_remove(index);
                    drop(future);
                    self.complete(invocations, invocation, system);
                    admit_events(invocations, self.schedule, [yielded, result?])?;
                }
                Poll::Ready(HandlerUpdate::Yielded(event)) => {
                    admit_events(invocations, self.schedule, [Some(event), None])?;
                    self.running[index].yielded = true;
                    self.has_yielded = true;
                    index += 1;
                }
                Poll::Pending => index += 1,
            }
        }
        Ok(())
    }

    fn complete(&mut self, invocations: &mut Invocations, invocation: usize, system: usize) {
        invocations[invocation]
            .as_mut()
            .expect("running event")
            .pending -= 1;
        self.running_counts[system] -= 1;
        if self.running_counts[system] == 0 {
            self.running_systems.remove(system);
            self.released.insert(system);
        }
    }

    fn poll_buffered(
        &mut self,
        invocations: &mut Invocations,
        cx: &mut Context<'_>,
    ) -> io::Result<()> {
        while let Poll::Ready(Some(outcome)) = self
            .buffered
            .as_mut()
            .expect("buffered polling")
            .poll_next(cx)
        {
            match outcome {
                Outcome::Complete {
                    invocation,
                    system,
                    yielded,
                    result,
                } => {
                    self.complete(invocations, invocation, system);
                    admit_events(invocations, self.schedule, [yielded, result?])?;
                }
                Outcome::Yielded(active, event) => {
                    self.buffered
                        .as_mut()
                        .expect("buffered polling")
                        .defer(active);
                    admit_events(invocations, self.schedule, [Some(event), None])?;
                }
            }
        }
        Ok(())
    }

    fn admit(
        &mut self,
        index: usize,
        invocation: &mut Invocation,
        cx: &mut Context<'_>,
    ) -> io::Result<FollowUps> {
        let mut blocked = 0;
        while blocked < invocation.blocked.len() {
            let system = invocation.blocked[blocked];
            if !self.schedule.conflicts[system].is_disjoint(self.released) && self.can_start(system)
            {
                invocation.blocked.remove(blocked);
                let (pending, follow_ups) = self.start(index, system, cx)?;
                invocation.pending += pending;
                if follow_ups.iter().any(Option::is_some) {
                    return Ok(follow_ups);
                }
            } else {
                blocked += 1;
            }
        }
        for system in invocation.next.by_ref() {
            if self.can_start(system) {
                let (pending, follow_ups) = self.start(index, system, cx)?;
                invocation.pending += pending;
                if follow_ups.iter().any(Option::is_some) {
                    return Ok(follow_ups);
                }
            } else {
                invocation.blocked.push(system);
            }
        }
        Ok([None, None])
    }

    fn can_start(&self, system: usize) -> bool {
        self.schedule.conflicts[system].is_disjoint(self.running_systems)
    }

    fn start(
        &mut self,
        invocation: usize,
        system: usize,
        cx: &mut Context<'_>,
    ) -> io::Result<(usize, FollowUps)> {
        let mut future = self.schedule.systems[system].run(
            self.components,
            self.world,
            self.events,
            self.storage,
        );
        let follow_ups = match future.poll_handler(cx) {
            Poll::Ready(HandlerUpdate::Complete { result, yielded }) => {
                return Ok((0, [yielded, result?]));
            }
            Poll::Ready(HandlerUpdate::Yielded(event)) => [Some(event), None],
            Poll::Pending => [None, None],
        };
        let running = Running {
            future,
            invocation,
            system,
            yielded: follow_ups[0].is_some(),
        };
        if let Some(buffered) = &mut self.buffered {
            buffered.defer(running);
        } else {
            self.has_yielded |= running.yielded;
            self.running.push(running);
            if self.polling == HandlerPolling::Auto && self.running.len() == BUFFER_THRESHOLD {
                let capacity = self.schedule.widest_step.max(BUFFER_THRESHOLD);
                let mut buffered = Box::new(EmittingSet::new(HandlerPolling::Bounded, capacity));
                for handler in self.running.drain(..) {
                    buffered.defer(handler);
                }
                self.has_yielded = false;
                self.buffered = Some(buffered);
            }
        }
        self.running_counts[system] += 1;
        self.running_systems.insert(system);
        Ok((1, follow_ups))
    }
}
