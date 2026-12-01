use sec::tasks::{Task, thread_pool::ThreadPoolBuilder};

#[tokio::test]
async fn shared_pool_returns_results_from_its_configured_workers() -> anyhow::Result<()> {
    let pool = ThreadPoolBuilder::new().num_threads(2).build()?;
    let shared = pool.clone();
    assert_eq!(shared.thread_num(), 2);

    let caller = std::thread::current().id();
    let payload = vec![3, 5, 7];
    let task: Task<_> = shared.spawn_compute(move || {
        let worker = std::thread::current().id();
        let sum = payload.into_iter().sum::<u32>();
        (worker, rayon::current_num_threads(), sum)
    });
    drop(pool);
    drop(shared);
    let (worker, threads, sum) = task.await;
    assert_ne!(caller, worker);
    assert_eq!(threads, 2);
    assert_eq!(sum, 15);
    assert_eq!(
        ThreadPoolBuilder::new()
            .num_threads(1)
            .build()?
            .spawn(|| 9)
            .await,
        9
    );
    Ok(())
}
