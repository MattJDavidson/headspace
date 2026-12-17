//! Background jobs only need to publish the latest progress or final
//! result. Replacing the task drops its slot and cancels further updates.
use dispatch::{Queue, QueuePriority};
use std::sync::{Arc, Mutex};

pub type Waker = fn();

pub struct Task<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> Task<T> {
    pub fn start(wake: Option<Waker>, job: impl FnOnce(&dyn Fn(T) -> bool) + Send + 'static) -> Self {
        let task = Self(Arc::default());
        let slot = Arc::downgrade(&task.0);
        Queue::global(QueuePriority::Default).exec_async(move || {
            job(&|value| {
                let Some(slot) = slot.upgrade() else { return false };
                *slot.lock().unwrap() = Some(value);
                if let Some(wake) = wake {
                    wake();
                }
                true
            });
        });
        task
    }

    pub fn take(&self) -> Option<T> {
        self.0.lock().unwrap().take()
    }
}
