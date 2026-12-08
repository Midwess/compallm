use super::{
    executor::{Invocations, Running},
    system_schedule::SystemBits,
};
use smallvec::{Array, SmallVec};
use std::{
    cell::{Cell, RefCell},
    mem,
    ops::{Deref, DerefMut},
};

/// Idle buffer sets an orchestrator keeps once no dispatch is using the pool.
const IDLE_LIMIT: usize = 32;

/// Buffers that emitting dispatches on one thread borrow.
///
/// Keeping them outside the dispatch future makes that future several hundred
/// bytes smaller, and reusing them means wide schedules stop allocating once warm.
///
/// While any dispatch holds a lease, returned sets stay in the pool, so a worker
/// with hundreds of suspended dispatches reuses its peak working set instead of
/// allocating for each one. When the last lease returns, the pool trims itself to
/// [`IDLE_LIMIT`] sets, which releases the memory of a burst once it has passed.
#[derive(Default)]
pub(super) struct ScratchPool {
    #[expect(
        clippy::vec_box,
        reason = "A leased box keeps each in-flight dispatch future one pointer wide."
    )]
    idle: RefCell<Vec<Box<Scratch>>>,
    leased: Cell<usize>,
}

#[derive(Default)]
pub(super) struct Scratch {
    pub(super) invocations: Invocations,
    pub(super) handlers: Vec<Running<'static>>,
    pub(super) counts: Vec<usize>,
    pub(super) running: SystemBits,
    pub(super) released: SystemBits,
}

impl ScratchPool {
    pub(super) fn lease(&self) -> Lease<'_> {
        let scratch = self.idle.borrow_mut().pop().unwrap_or_default();
        self.leased.set(self.leased.get() + 1);
        Lease {
            pool: self,
            scratch: Some(scratch),
        }
    }
}

/// Returns its buffers to the pool when the dispatch finishes or is dropped.
pub(super) struct Lease<'p> {
    pool: &'p ScratchPool,
    scratch: Option<Box<Scratch>>,
}

impl Deref for Lease<'_> {
    type Target = Scratch;

    fn deref(&self) -> &Scratch {
        self.scratch.as_deref().expect("leased scratch")
    }
}

impl DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut Scratch {
        self.scratch.as_deref_mut().expect("leased scratch")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let leased = self.pool.leased.get() - 1;
        self.pool.leased.set(leased);
        let mut idle = self.pool.idle.borrow_mut();
        if let Some(scratch) = self.scratch.take() {
            idle.push(scratch);
        }
        if leased == 0 && idle.len() > IDLE_LIMIT {
            idle.truncate(IDLE_LIMIT);
            idle.shrink_to_fit();
        }
    }
}

/// Moves a stored buffer's heap storage into a vector whose elements may borrow
/// the current dispatch. The stored vector is always empty.
pub(super) fn lend<Stored, A: Array>(home: &mut Vec<Stored>) -> SmallVec<A> {
    SmallVec::from_vec(reuse(mem::take(home)))
}

/// Empties a lent vector and keeps its heap storage for the next dispatch.
pub(super) fn give_back<Stored, A: Array>(home: &mut Vec<Stored>, mut items: SmallVec<A>) {
    items.clear();
    *home = reuse(items.into_vec());
}

/// Empties a vector and moves its allocation to another element type.
///
/// The element types differ only in lifetimes, so they share a layout and the
/// standard library collects in place without allocating.
fn reuse<T, U>(mut items: Vec<T>) -> Vec<U> {
    items.clear();
    items
        .into_iter()
        .map(|_| unreachable!("the vector was cleared"))
        .collect()
}
