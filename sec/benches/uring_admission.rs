#[cfg(target_os = "linux")]
#[path = "../src/tasks/uring_pool/job.rs"]
mod job;
#[cfg(target_os = "linux")]
#[path = "../src/tasks/uring_pool/worker.rs"]
mod worker;

#[cfg(target_os = "linux")]
mod admission;

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    admission::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {}
