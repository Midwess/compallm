mod function_system;
mod observer;
mod param;

use super::{
    World,
    future_storage::{FutureStorage, HandlerResult, StoredFuture},
    schedule::{EventBlocks, EventMatcher},
    state::ComponentValues,
};

pub use function_system::AsyncComponent;
pub(super) use function_system::Handler;
pub(super) use observer::Observer;
pub(super) use param::Access;

pub(super) trait System<E> {
    fn can_emit(&self) -> bool;

    fn run<'a>(
        &'a self,
        components: &'a ComponentValues,
        world: &'a World,
        events: EventMatcher<'a>,
        storage: &'a FutureStorage,
    ) -> StoredFuture<'a, E>;
}
