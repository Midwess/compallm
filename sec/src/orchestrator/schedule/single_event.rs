use super::super::{World, future_storage::FutureStorage, state::ComponentValues};
use super::{
    EventMatcher, HandlerPolling,
    buffered::{BUFFER_THRESHOLD, StepSet},
    system_schedule::{SystemBits, SystemSchedule},
};
use std::{
    future::{Future, poll_fn},
    io,
    ops::Range,
    pin::Pin,
    task::Poll,
};

pub(super) async fn run_group(
    schedule: &SystemSchedule,
    step: Range<usize>,
    components: &ComponentValues,
    world: &World,
    events: EventMatcher<'_>,
    storage: &FutureStorage,
    polling: HandlerPolling,
) -> io::Result<()> {
    // The handler futures live in the entity's arena, which resets before every step,
    // so the dispatch future holds a slice reference instead of eight inline slots.
    let mut futures = storage.slots(step.len());
    let mut running = SystemBits::new(schedule.systems.len());
    let mut ready = SystemBits::new(schedule.systems.len());
    let mut blocked = SystemBits::new(schedule.systems.len());
    let mut remaining = step.len();
    let mut pending = 0;
    let mut buffered = match polling {
        HandlerPolling::Growable | HandlerPolling::Bounded => {
            Some(Box::new(StepSet::new(polling, remaining)))
        }
        HandlerPolling::Auto | HandlerPolling::Scan => None,
    };
    let can_promote = polling == HandlerPolling::Auto && remaining >= BUFFER_THRESHOLD;
    for system in step.clone() {
        ready.insert(system);
    }

    poll_fn(|cx| {
        if let Some(set) = &mut buffered {
            while let Poll::Ready(Some((system, result))) = set.poll_next(cx) {
                result?;
                running.remove(system);
                ready.insert_intersection(&schedule.conflicts[system], &blocked);
                remaining -= 1;
            }
        } else {
            for word in 0..running.words() {
                for system in running.ones_in_word(word) {
                    let slot = &mut futures[system - step.start];
                    let future = slot.as_mut().expect("running handler");
                    if let Poll::Ready(result) = Pin::new(future).poll(cx) {
                        *slot = None;
                        running.remove(system);
                        ready.insert_intersection(&schedule.conflicts[system], &blocked);
                        remaining -= 1;
                        pending -= 1;
                        result?;
                    }
                }
            }
        }
        let mut registered = false;
        for word in 0..ready.words() {
            for system in ready.ones_in_word(word) {
                ready.remove(system);
                if !schedule.conflicts[system].is_disjoint(&running) {
                    blocked.insert(system);
                    continue;
                }
                blocked.remove(system);
                let mut future = schedule.systems[system].run(components, world, events, storage);
                match Pin::new(&mut future).poll(cx) {
                    Poll::Pending => {
                        running.insert(system);
                        if let Some(set) = &mut buffered {
                            set.push(system, future);
                            registered = true;
                        } else {
                            futures[system - step.start] = Some(future);
                            pending += 1;
                            if can_promote && pending == BUFFER_THRESHOLD {
                                let mut set =
                                    Box::new(StepSet::new(HandlerPolling::Bounded, step.len()));
                                for (offset, slot) in futures.iter_mut().enumerate() {
                                    if let Some(future) = slot.take() {
                                        set.push(step.start + offset, future);
                                    }
                                }
                                buffered = Some(set);
                                registered = true;
                            }
                        }
                    }
                    Poll::Ready(result) => {
                        remaining -= 1;
                        result?;
                    }
                }
            }
        }
        if remaining == 0 {
            Poll::Ready(Ok(()))
        } else {
            if registered {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        }
    })
    .await
}
