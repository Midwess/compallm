use super::{
    Access, ComponentValues, EventBlocks, EventMatcher, FutureStorage, HandlerResult, StoredFuture,
    System, World,
    param::{Param, for_each_parameter_tuple, validate_access},
};
use std::{any::Any, future::Future, io, marker::PhantomData, ops::AsyncFn};

pub struct AsyncComponent<F, Params> {
    function: F,
    params: PhantomData<fn() -> Params>,
}

impl<F, Params> AsyncComponent<F, Params> {
    #[expect(
        private_bounds,
        reason = "The declaration API infers parameters through the internal handler trait."
    )]
    pub fn new(function: F) -> Self
    where
        F: Handler<Params>,
    {
        Self {
            function,
            params: PhantomData,
        }
    }

    pub(in crate::orchestrator) fn compile(self) -> io::Result<(Box<dyn System>, Vec<Access>)>
    where
        F: Handler<Params> + 'static,
        Params: 'static,
    {
        let mut access = Vec::new();
        let state = F::bind(&mut access);
        validate_access(&access)?;
        Ok((
            Box::new(FunctionSystem {
                declaration: self,
                state,
            }),
            access,
        ))
    }
}

struct FunctionSystem<F: Handler<P>, P> {
    declaration: AsyncComponent<F, P>,
    state: F::State,
}

impl<F: Handler<Params>, Params> System for FunctionSystem<F, Params> {
    fn can_emit(&self) -> bool {
        F::CAN_EMIT
    }

    fn run<'a>(
        &'a self,
        components: &'a ComponentValues,
        world: &'a World,
        events: EventMatcher<'a>,
        storage: &'a FutureStorage,
    ) -> StoredFuture<'a> {
        let work = self
            .declaration
            .function
            .run(&self.state, components, world, events);
        if F::STREAMS {
            storage.store_stream(work)
        } else {
            storage.store(work)
        }
    }
}

pub(in crate::orchestrator) trait Handler<Params> {
    const STREAMS: bool = false;
    const CAN_EMIT: bool;
    type State: 'static;
    fn run(
        &self,
        state: &Self::State,
        components: &ComponentValues,
        world: &World,
        events: EventMatcher<'_>,
    ) -> impl Future<Output = HandlerResult>;
    fn bind(output: &mut Vec<Access>) -> Self::State;
}

trait HandlerOutput {
    const CAN_EMIT: bool;
    fn follow_up(self, events: EventMatcher<'_>) -> Option<EventBlocks>;
}

impl HandlerOutput for () {
    const CAN_EMIT: bool = false;
    fn follow_up(self, _: EventMatcher<'_>) -> Option<EventBlocks> {
        None
    }
}

impl<E: Any> HandlerOutput for Option<E> {
    const CAN_EMIT: bool = true;
    fn follow_up(self, events: EventMatcher<'_>) -> Option<EventBlocks> {
        self.and_then(|event| events.matching_blocks(&event))
    }
}

impl<F: AsyncFn() -> io::Result<O>, O: HandlerOutput> Handler<()> for F {
    const CAN_EMIT: bool = O::CAN_EMIT;
    type State = ();

    async fn run(
        &self,
        _: &(),
        _: &ComponentValues,
        _: &World,
        events: EventMatcher<'_>,
    ) -> HandlerResult {
        Ok(self().await?.follow_up(events))
    }

    fn bind(_: &mut Vec<Access>) {}
}

macro_rules! impl_handler {
    ($($param:ident),+) => {
        impl<F, O: HandlerOutput, $($param: Param),+> Handler<($($param,)+)> for F
        where
            F: AsyncFn($($param),+) -> io::Result<O>
                + for<'a> AsyncFn($($param::Item<'a>),+) -> io::Result<O>,
        {
            const STREAMS: bool = false $(|| $param::STREAMS)+;
            const CAN_EMIT: bool = O::CAN_EMIT || <F as Handler<($($param,)+)>>::STREAMS;

            type State = ($($param::State,)+);

            #[allow(non_snake_case)]
            async fn run(&self, state: &Self::State, components: &ComponentValues, world: &World, events: EventMatcher<'_>) -> HandlerResult {
                #[allow(non_snake_case)]
                async fn invoke<O, $($param),+>(
                    handler: impl AsyncFn($($param),+) -> io::Result<O>,
                    $($param: $param),+
                ) -> io::Result<O> {
                    handler($($param),+).await
                }
                let ($($param,)+) = state;
                Ok(invoke(self, $($param::fetch($param, components, world, Some(events))?),+).await?.follow_up(events))
            }

            fn bind(output: &mut Vec<Access>) -> Self::State {
                ($($param::bind(output),)+)
            }
        }
    };
}

for_each_parameter_tuple!(impl_handler);
impl_handler!(A, B, C, D, E, G, H, I, J);
