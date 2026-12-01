//! Task handles and executors for CPU work, async work, and local ring I/O.

pub mod task_pool;
pub mod thread_pool;
#[cfg(target_os = "linux")]
pub mod uring_pool;
#[cfg(target_os = "linux")]
pub mod uring_task;

pub use async_executor::Task;
