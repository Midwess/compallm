//! Task handles and executors for CPU work, async work, and thread-local tasks.

pub mod local_pool;
pub mod task_pool;
pub mod thread_pool;

pub use async_executor::Task;
