use crate::VirTemp;
use async_lock::Semaphore;
use compallm_utils::rayon_ext::spawn_async;
use crossbeam_queue::ArrayQueue;
use rayon::prelude::*;
use std::{fs::File, io, sync::Arc};

const CAPACITY: usize = 100;

/// A shared pool of anonymous temporary files on the Linux disk.
#[derive(Clone)]
pub struct Pool {
    files: Arc<ArrayQueue<File>>,
    refill: Arc<Semaphore>,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            files: Arc::new(ArrayQueue::new(CAPACITY)),
            refill: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Pool {
    /// Leases a file with a logical length of zero.
    pub async fn retrieve(&self) -> io::Result<VirTemp> {
        if let Some(file) = self.files.pop() {
            return Ok(VirTemp::new(self.clone(), file));
        }

        if let Some(refill) = self.refill.try_acquire_arc() {
            if let Some(file) = self.files.pop() {
                return Ok(VirTemp::new(self.clone(), file));
            }

            let files = Arc::clone(&self.files);
            let result = spawn_async(move || {
                let _refill = refill;
                (0..CAPACITY).into_par_iter().try_for_each(|_| {
                    if !files.is_full() {
                        let file = tempfile::tempfile_in("/var/tmp")?;
                        let _ = files.push(file);
                    }
                    Ok::<_, io::Error>(())
                })
            })
            .await;

            if let Some(file) = self.files.pop() {
                return Ok(VirTemp::new(self.clone(), file));
            }
            result?;
        }

        let file = spawn_async(|| tempfile::tempfile_in("/var/tmp")).await?;
        Ok(VirTemp::new(self.clone(), file))
    }

    pub(super) fn release(&self, file: File) {
        let _ = self.files.push(file);
    }
}
