//! Generic coalesced worker -> GTK main-thread channel.
//!
//! Replaces per-worker `thread_local!` drain statics with one shared registry
//! keyed by channel ID and a typed [`MainThreadChannel<T>`] / [`MainThreadSender<T>`] pair.

use gtk4::glib;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

static NEXT_CHANNEL_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static DRAIN_REGISTRY: RefCell<HashMap<u64, Rc<dyn Fn()>>> = RefCell::new(HashMap::new());
}

type WakeupFn = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

fn glib_wakeup() -> WakeupFn {
    Arc::new(|f| {
        glib::idle_add_once(f);
    })
}

/// Cloneable, thread-safe sender half of a [`MainThreadChannel`].
pub(crate) struct MainThreadSender<T> {
    id: u64,
    tx: Arc<Mutex<mpsc::Sender<T>>>,
    pending: Arc<AtomicBool>,
    wakeup: WakeupFn,
}

impl<T> Clone for MainThreadSender<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            tx: self.tx.clone(),
            pending: self.pending.clone(),
            wakeup: self.wakeup.clone(),
        }
    }
}

impl<T: Send + 'static> MainThreadSender<T> {
    /// Enqueues `value` and coalesces main-thread wakeups so at most one drain
    /// is scheduled at a time.
    pub(crate) fn send(&self, value: T) {
        if let Ok(guard) = self.tx.lock() {
            let _ = guard.send(value);
        }
        if !self.pending.swap(true, Ordering::AcqRel) {
            let id = self.id;
            (self.wakeup)(Box::new(move || {
                invoke_registered_drain(id);
            }));
        }
    }
}

fn invoke_registered_drain(id: u64) {
    let cb = DRAIN_REGISTRY.with(|reg| reg.borrow().get(&id).cloned());
    if let Some(f) = cb {
        f();
    }
}

/// Receives values sent from background threads on the GTK main thread.
pub(crate) struct MainThreadChannel<T> {
    id: u64,
    rx: mpsc::Receiver<T>,
    pending: Arc<AtomicBool>,
}

/// Keeps a registered [`MainThreadChannel`] drain active until dropped.
pub(crate) struct MainThreadDrain {
    id: u64,
}

impl Drop for MainThreadDrain {
    fn drop(&mut self) {
        DRAIN_REGISTRY.with(|reg| {
            reg.borrow_mut().remove(&self.id);
        });
    }
}

impl<T: Send + 'static> MainThreadChannel<T> {
    /// Creates a new channel backed by `glib::idle_add_once`.
    pub(crate) fn new() -> (Self, MainThreadSender<T>) {
        Self::with_wakeup(glib_wakeup())
    }

    fn with_wakeup(wakeup: WakeupFn) -> (Self, MainThreadSender<T>) {
        let id = NEXT_CHANNEL_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        let pending = Arc::new(AtomicBool::new(false));
        let sender = MainThreadSender {
            id,
            tx: Arc::new(Mutex::new(tx)),
            pending: pending.clone(),
            wakeup,
        };
        let channel = Self { id, rx, pending };
        (channel, sender)
    }

    /// Registers a per-event handler on the current (GTK main) thread and drains
    /// any messages already buffered before attachment.
    pub(crate) fn attach(self, mut on_event: impl FnMut(T) + 'static) -> MainThreadDrain {
        self.attach_batch(move |batch| {
            for ev in batch {
                on_event(ev);
            }
        })
    }

    /// Registers a batched handler on the current (GTK main) thread. Each wakeup
    /// clears the pending flag, drains all currently queued items into a `Vec<T>`,
    /// and invokes `on_batch` once (skipped if empty).
    pub(crate) fn attach_batch(
        self,
        on_batch: impl FnMut(Vec<T>) + 'static,
    ) -> MainThreadDrain {
        let id = self.id;
        let rx = self.rx;
        let pending = self.pending;
        let on_batch = RefCell::new(on_batch);
        let drain_fn: Rc<dyn Fn()> = Rc::new(move || {
            pending.store(false, Ordering::Release);
            let mut batch = Vec::new();
            while let Ok(item) = rx.try_recv() {
                batch.push(item);
            }
            if !batch.is_empty() {
                (on_batch.borrow_mut())(batch);
            }
        });
        DRAIN_REGISTRY.with(|reg| {
            reg.borrow_mut().insert(id, drain_fn.clone());
        });
        // Flush any events sent by workers before attach_batch ran.
        drain_fn();
        MainThreadDrain { id }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_wakeup() -> (WakeupFn, Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>) {
        let queue: Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>> = Arc::new(Mutex::new(Vec::new()));
        let q = queue.clone();
        let wake: WakeupFn = Arc::new(move |f| {
            q.lock().unwrap().push(f);
        });
        (wake, queue)
    }

    #[test]
    fn coalesces_bursts_and_rearms_after_drain() {
        let (wake, queue) = test_wakeup();
        let (ch, tx) = MainThreadChannel::<i32>::with_wakeup(wake);
        let received = Rc::new(RefCell::new(Vec::new()));
        let r = received.clone();
        let _drain = ch.attach_batch(move |batch| {
            r.borrow_mut().push(batch);
        });

        tx.send(1);
        tx.send(2);
        tx.send(3);
        assert_eq!(
            queue.lock().unwrap().len(),
            1,
            "burst should schedule one wakeup"
        );

        let task = queue.lock().unwrap().remove(0);
        task();
        assert_eq!(*received.borrow(), vec![vec![1, 2, 3]]);

        tx.send(4);
        assert_eq!(
            queue.lock().unwrap().len(),
            1,
            "drain should re-arm wakeup"
        );
        let task2 = queue.lock().unwrap().remove(0);
        task2();
        assert_eq!(*received.borrow(), vec![vec![1, 2, 3], vec![4]]);
    }

    #[test]
    fn flushes_messages_sent_before_attach_and_skips_empty_late_wakeup() {
        let (wake, queue) = test_wakeup();
        let (ch, tx) = MainThreadChannel::<&'static str>::with_wakeup(wake);
        tx.send("early-1");
        tx.send("early-2");
        assert_eq!(queue.lock().unwrap().len(), 1);

        let batches = Rc::new(RefCell::new(Vec::new()));
        let b = batches.clone();
        let _drain = ch.attach_batch(move |batch| {
            b.borrow_mut().push(batch);
        });
        assert_eq!(*batches.borrow(), vec![vec!["early-1", "early-2"]]);

        // Late wakeup sees an empty queue and does not emit an empty batch.
        let late = queue.lock().unwrap().remove(0);
        late();
        assert_eq!(batches.borrow().len(), 1);
    }

    #[test]
    fn drop_unregisters_drain_safely() {
        let (wake, queue) = test_wakeup();
        let (ch, tx) = MainThreadChannel::<i32>::with_wakeup(wake);
        let count = Rc::new(RefCell::new(0usize));
        let c = count.clone();
        let drain = ch.attach(move |_| {
            *c.borrow_mut() += 1;
        });

        drop(drain);
        tx.send(99);
        let task = queue.lock().unwrap().remove(0);
        task();
        assert_eq!(*count.borrow(), 0);
    }

    #[test]
    fn cloned_senders_deliver_from_worker_threads() {
        let (wake, queue) = test_wakeup();
        let (ch, tx) = MainThreadChannel::<usize>::with_wakeup(wake);
        let got = Rc::new(RefCell::new(Vec::new()));
        let g = got.clone();
        let _drain = ch.attach(move |v| {
            g.borrow_mut().push(v);
        });

        let handles: Vec<_> = (0..4)
            .map(|i| {
                let s = tx.clone();
                std::thread::spawn(move || s.send(i))
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        while let Some(task) = {
            let mut q = queue.lock().unwrap();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        } {
            task();
        }
        let mut sorted = got.borrow().clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3]);
    }
}
