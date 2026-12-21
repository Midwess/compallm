use super::super::{AsyncComponent, EventDeclarations, EventHandlers, Parallel, system::Handler};
use super::system_schedule::{EventSchedule, SystemSchedule};
use std::{any::Any, io, ops::Range};

/// Event declarations that can be compiled into a schedule.
pub trait OrderedEvents<Error = io::Error>: EventDeclarations + BuildSchedule<Error> {}

impl<T: EventDeclarations + BuildSchedule<Error>, Error> OrderedEvents<Error> for T {}

pub trait BuildSchedule<Error> {
    fn build(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()>;
}

impl<Error> BuildSchedule<Error> for () {
    fn build(self, _: &mut SystemSchedule<Error>) -> io::Result<()> {
        Ok(())
    }
}

impl<E, H, Rest, Error> BuildSchedule<Error> for (EventHandlers<E, H>, Rest)
where
    E: Any + PartialEq,
    H: HandlerList<Error>,
    Rest: BuildSchedule<Error>,
{
    fn build(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()> {
        let (event, handlers) = self.0.into_parts();
        let mut steps = Vec::new();
        let start = schedule.systems.len();
        handlers.build_steps(schedule, &mut steps)?;
        schedule.events.push(EventSchedule {
            matches: Box::new(move |candidate| candidate.downcast_ref::<E>() == Some(&event)),
            steps,
            can_emit: schedule.systems[start..]
                .iter()
                .any(|system| system.can_emit()),
        });
        self.1.build(schedule)
    }
}

trait HandlerList<Error> {
    fn build_steps(
        self,
        schedule: &mut SystemSchedule<Error>,
        steps: &mut Vec<Range<usize>>,
    ) -> io::Result<()>;
    fn build_group(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()>;
}

impl<Error> HandlerList<Error> for () {
    fn build_steps(
        self,
        _: &mut SystemSchedule<Error>,
        _: &mut Vec<Range<usize>>,
    ) -> io::Result<()> {
        Ok(())
    }

    fn build_group(self, _: &mut SystemSchedule<Error>) -> io::Result<()> {
        Ok(())
    }
}

impl<Error, H: HandlerConfig<Error>, Rest: HandlerList<Error>> HandlerList<Error> for (H, Rest) {
    fn build_steps(
        self,
        schedule: &mut SystemSchedule<Error>,
        steps: &mut Vec<Range<usize>>,
    ) -> io::Result<()> {
        let start = schedule.systems.len();
        self.0.build(schedule)?;
        steps.push(start..schedule.systems.len());
        self.1.build_steps(schedule, steps)
    }

    fn build_group(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()> {
        self.0.build(schedule)?;
        self.1.build_group(schedule)
    }
}

trait HandlerConfig<Error> {
    fn build(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()>;
}

impl<F: Handler<P, Error> + 'static, P: 'static, Error: 'static> HandlerConfig<Error>
    for AsyncComponent<F, P, Error>
{
    fn build(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()> {
        let (system, declared) = self.compile()?;
        schedule.push(system, declared);
        Ok(())
    }
}

impl<Error, H: HandlerList<Error>> HandlerConfig<Error> for Parallel<H> {
    fn build(self, schedule: &mut SystemSchedule<Error>) -> io::Result<()> {
        self.0.build_group(schedule)
    }
}
