mod admission;

#[path = "../src/tasks/uring_pool/job.rs"]
mod job;
#[path = "../src/tasks/uring_pool/worker.rs"]
mod worker;

fn main() -> std::io::Result<()> {
    admission::run()
}
