//! One writer for profiles.json. A burst of UI changes replaces the pending
//! snapshot instead of queuing an unbounded number of copies of the store.

use std::{
    io,
    sync::{Arc, Mutex, mpsc::{self, SyncSender, TrySendError}},
    thread::{self, JoinHandle},
};

use super::Store;
use crate::log;

pub struct Writer {
    pending: Arc<Mutex<Option<Store>>>,
    wake: Option<SyncSender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn start() -> io::Result<Self> {
        Self::with_sink(Store::save)
    }

    fn with_sink(write: impl Fn(&Store) -> io::Result<()> + Send + 'static) -> io::Result<Self> {
        let pending = Arc::new(Mutex::new(None));
        let next = Arc::clone(&pending);
        let (wake, requests) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("profile-writer".into()).spawn(move || {
            while requests.recv().is_ok() {
                // Release the lock before serialisation and disk I/O.
                let snapshot = next.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(store) = snapshot
                    && let Err(error) = write(&store)
                {
                    log::error("store", format!("can't save: {error}"));
                }
            }
        })?;
        Ok(Self { pending, wake: Some(wake), worker: Some(worker) })
    }

    /// False if the worker has exited: the caller must save synchronously.
    pub fn queue(&self, store: &Store) -> bool {
        let snapshot = store.clone();
        let old = self.pending.lock().unwrap_or_else(|e| e.into_inner()).replace(snapshot);
        drop(old);
        matches!(self.wake.as_ref().unwrap().try_send(()), Ok(()) | Err(TrySendError::Full(())))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing the sender still delivers its last queued wakeup.
        self.wake.take();
        if self.worker.take().is_some_and(|handle| handle.join().is_err()) {
            log::error("store", "profile writer stopped unexpectedly");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_writer_coalesces_changes_and_flushes_on_drop() {
        let (sent, writes) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let writer = Writer::with_sink(move |store| {
            sent.send(store.selected.clone()).unwrap();
            if store.selected.is_none() {
                wait.recv().unwrap();
            }
            Ok(())
        }).unwrap();
        let mut store = Store::default();
        assert!(writer.queue(&store));
        assert_eq!(writes.recv().unwrap(), None);
        store.selected = Some("old".into());
        assert!(writer.queue(&store));
        store.selected = Some("latest".into());
        assert!(writer.queue(&store));
        resume.send(()).unwrap();
        drop(writer);
        assert_eq!(writes.into_iter().collect::<Vec<_>>(), [store.selected]);
    }
}
