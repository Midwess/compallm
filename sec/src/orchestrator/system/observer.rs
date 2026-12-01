use super::{
    super::{Components, World},
    param::{ObserverParam, for_each_parameter_tuple, validate_access},
};
use std::{future::Future, io, ops::AsyncFnMut};

pub(in crate::orchestrator) trait Observer<Params, Event> {
    type State;

    fn bind() -> io::Result<Self::State>;
    fn next(
        &mut self,
        state: &Self::State,
        components: &mut Components,
        world: &World,
    ) -> impl Future<Output = io::Result<Option<Event>>>;
}

impl<F, Event> Observer<(), Event> for F
where
    F: AsyncFnMut() -> io::Result<Option<Event>>,
{
    type State = ();

    fn bind() -> io::Result<()> {
        Ok(())
    }

    async fn next(&mut self, _: &(), _: &mut Components, _: &World) -> io::Result<Option<Event>> {
        self().await
    }
}

#[doc(hidden)]
pub struct AllComponents;

impl<F, Event> Observer<AllComponents, Event> for F
where
    F: AsyncFnMut(&mut Components) -> io::Result<Option<Event>>,
{
    type State = ();

    fn bind() -> io::Result<()> {
        Ok(())
    }

    async fn next(
        &mut self,
        _: &(),
        components: &mut Components,
        _: &World,
    ) -> io::Result<Option<Event>> {
        self(components).await
    }
}

macro_rules! impl_observer {
    ($($param:ident),+) => {
        impl<F, Event, $($param: ObserverParam),+> Observer<($($param,)+), Event> for F
        where
            F: AsyncFnMut($($param),+) -> io::Result<Option<Event>>
                + for<'a> AsyncFnMut($($param::Item<'a>),+) -> io::Result<Option<Event>>,
        {
            type State = ($($param::State,)+);

            fn bind() -> io::Result<Self::State> {
                let mut access = Vec::new();
                let state = ($($param::bind(&mut access),)+);
                validate_access(&access)?;
                Ok(state)
            }

            #[allow(non_snake_case)]
            async fn next(
                &mut self,
                state: &Self::State,
                components: &mut Components,
                world: &World,
            ) -> io::Result<Option<Event>> {
                async fn invoke<Event, $($param),+>(
                    mut observer: impl AsyncFnMut($($param),+) -> io::Result<Option<Event>>,
                    $($param: $param),+
                ) -> io::Result<Option<Event>> {
                    observer($($param),+).await
                }

                let ($($param,)+) = state;
                invoke(self, $($param::fetch($param, components.values(), world, None)?),+).await
            }
        }
    };
}

for_each_parameter_tuple!(impl_observer);
