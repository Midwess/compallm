use std::{future::Future, io};

pub use midwess_uring::spawn as spawn_uring;

/// Drives connection tasks and ring completions on the current thread.
pub struct UringRuntime {
    runtime: midwess_uring::Runtime,
}

impl UringRuntime {
    /// Creates a ring runtime on the current thread.
    pub fn new() -> io::Result<Self> {
        let runtime = midwess_uring::Runtime::new(&midwess_uring::builder())?;
        Ok(Self { runtime })
    }

    /// Drives the supplied future and local tasks until the supplied future completes.
    pub async fn run<F: Future>(&mut self, future: F) -> F::Output {
        self.runtime.run(future).await
    }

    /// Runs the supplied future to completion on the current thread.
    pub fn block_on<F: Future>(&mut self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }
}
