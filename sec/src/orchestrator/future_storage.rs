use super::schedule::{EventBlocks, poll_stream_item};
use bumpalo::{Bump, boxed::Box as ArenaBox};
use futures_lite::Stream;
use pin_project_lite::pin_project;
use smallvec::SmallVec;
use std::{
    alloc::Layout,
    cell::RefCell,
    future::Future,
    io,
    ops::{Deref, DerefMut},
    pin::Pin,
    ptr::{self, NonNull},
    task::{Context, Poll},
};

#[derive(Default)]
pub(super) struct FutureStorage {
    arena: Bump,
    available: RefCell<SmallVec<[Slot; 2]>>,
    recycle_slots: bool,
}

#[derive(Clone, Copy)]
struct Slot {
    pointer: NonNull<u8>,
    layout: Layout,
}

pub(super) struct StoredFuture<'a> {
    future: Option<Pin<ArenaBox<'a, dyn HandlerTask + 'a>>>,
    storage: Option<&'a FutureStorage>,
}

impl FutureStorage {
    pub(super) fn prepare(&mut self, recycle_slots: bool) {
        if self.recycle_slots != recycle_slots {
            self.reset();
            self.recycle_slots = recycle_slots;
        }
    }

    pub(super) fn reset(&mut self) {
        self.available.get_mut().clear();
        self.arena.reset();
    }

    /// Allocates empty handler slots that live until the next reset.
    ///
    /// Only the non-emitting executor uses this, because it resets the arena before
    /// every step. Dropping the returned slots drops any handler futures still in them.
    pub(super) fn slots<'a>(&'a self, len: usize) -> Slots<'a> {
        debug_assert!(
            !self.recycle_slots,
            "the emitting executor never resets the arena, so slots would accumulate"
        );
        Slots(self.arena.alloc_slice_fill_with(len, |_| None))
    }

    pub(super) fn store<'a, F: Future<Output = HandlerResult> + 'a>(
        &'a self,
        work: F,
    ) -> StoredFuture<'a> {
        self.store_task(FutureTask { work })
    }

    pub(super) fn store_stream<'a, F: Future<Output = HandlerResult> + 'a>(
        &'a self,
        work: F,
    ) -> StoredFuture<'a> {
        self.store_task(StreamTask { work: Some(work) })
    }

    fn store_task<'a, F: HandlerTask + 'a>(&'a self, work: F) -> StoredFuture<'a> {
        let layout = Layout::new::<F>();
        let slot = if self.recycle_slots {
            let mut available = self.available.borrow_mut();
            if let Some(index) = available.iter().rposition(|slot| slot.layout == layout) {
                available.swap_remove(index)
            } else {
                Slot {
                    pointer: self.arena.alloc_layout(layout),
                    layout,
                }
            }
        } else {
            Slot {
                pointer: self.arena.alloc_layout(layout),
                layout,
            }
        };
        let pointer = slot.pointer.cast::<F>().as_ptr();
        // SAFETY: The removed slot is vacant and has F's exact layout, alignment, and provenance.
        unsafe { pointer.write(work) };
        let pointer: *mut dyn HandlerTask = pointer;
        // SAFETY: The arena owns this allocation and the pinned box owns the initialized
        // future. StoredFuture drops that box before putting the slot back in circulation.
        let future = Pin::from(unsafe { ArenaBox::from_raw(pointer) });
        StoredFuture {
            future: Some(future),
            storage: self.recycle_slots.then_some(self),
        }
    }
}

/// Handler futures for one parallel group, stored in the arena.
pub(super) struct Slots<'a>(&'a mut [Option<StoredFuture<'a>>]);

impl<'a> Deref for Slots<'a> {
    type Target = [Option<StoredFuture<'a>>];

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl DerefMut for Slots<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
    }
}

impl Drop for Slots<'_> {
    fn drop(&mut self) {
        // The arena does not run destructors, so release each handler's borrows here.
        self.0.fill_with(|| None);
    }
}

impl StoredFuture<'_> {
    pub(super) fn poll_handler(&mut self, cx: &mut Context<'_>) -> Poll<HandlerUpdate> {
        self.future
            .as_mut()
            .expect("stored handler")
            .as_mut()
            .poll_handler(cx)
    }
}

impl Future for StoredFuture<'_> {
    type Output = HandlerResult;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.future
            .as_mut()
            .expect("stored handler")
            .as_mut()
            .poll_future(cx)
    }
}

pub(super) type HandlerResult = io::Result<Option<EventBlocks>>;

pub(super) enum HandlerUpdate {
    Yielded(EventBlocks),
    Complete {
        result: HandlerResult,
        yielded: Option<EventBlocks>,
    },
}

trait HandlerTask {
    fn poll_future(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<HandlerResult> {
        unreachable!("stream handlers use the event executor")
    }

    fn poll_handler(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<HandlerUpdate>;
}

pin_project! {
    struct FutureTask<F> {
        #[pin]
        work: F,
    }
}

impl<F: Future<Output = HandlerResult>> HandlerTask for FutureTask<F> {
    fn poll_future(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<HandlerResult> {
        self.project().work.poll(cx)
    }

    fn poll_handler(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<HandlerUpdate> {
        self.poll_future(cx).map(|result| HandlerUpdate::Complete {
            result,
            yielded: None,
        })
    }
}

pin_project! {
    struct StreamTask<F> {
        #[pin]
        work: Option<F>,
    }
}

impl<F: Future<Output = HandlerResult>> Stream for StreamTask<F> {
    type Item = HandlerUpdate;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<HandlerUpdate>> {
        let stream = std::ptr::from_ref(self.as_ref().get_ref()).cast();
        let mut task = self.project();
        let Some(work) = task.work.as_mut().as_pin_mut() else {
            return Poll::Ready(None);
        };
        let (result, yielded) = poll_stream_item(stream, || work.poll(cx));
        match (result, yielded) {
            (Poll::Ready(result), yielded) => {
                task.work.set(None);
                Poll::Ready(Some(HandlerUpdate::Complete { result, yielded }))
            }
            (Poll::Pending, Some(item)) => Poll::Ready(Some(HandlerUpdate::Yielded(item))),
            (Poll::Pending, None) => Poll::Pending,
        }
    }
}

impl<F: Future<Output = HandlerResult>> HandlerTask for StreamTask<F> {
    fn poll_handler(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<HandlerUpdate> {
        self.poll_next(cx)
            .map(|item| item.expect("completed stream is no longer scheduled"))
    }
}

impl Drop for StoredFuture<'_> {
    fn drop(&mut self) {
        let future = self.future.take().expect("stored future");
        if let Some(storage) = self.storage {
            let layout = Layout::for_value(future.as_ref().get_ref());
            // SAFETY: Only the owning pointer is moved. The future is dropped
            // in place before the allocation is made available for reuse.
            let pointer = ArenaBox::into_raw(unsafe { Pin::into_inner_unchecked(future) });
            // SAFETY: This pointer still owns the initialized future and its drop glue.
            unsafe { ptr::drop_in_place(pointer) };
            storage.available.borrow_mut().push(Slot {
                pointer: NonNull::new(pointer.cast()).expect("arena allocation"),
                layout,
            });
        }
    }
}
