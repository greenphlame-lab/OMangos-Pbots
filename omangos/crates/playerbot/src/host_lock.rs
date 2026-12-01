//! Silvermoon (our fork): taking a host singleton's lock without starving the Tokio runtime.
//!
//! The playerbot host singletons (`random_mgr::host`, `itempool::host`) hold a `parking_lot`
//! mutex while they call into their world, and those calls can block on a database read through
//! `rt_bridge::block_anywhere` (`block_in_place` + `Handle::block_on`). `Handle::block_on` does not
//! drive the runtime's I/O driver: the read only finishes while some worker thread is free to poll
//! it. A map task that meets the held lock with a plain `lock()` parks its worker in a futex, so
//! once every worker is parked that way nothing polls the read, the holder never lets go, and the
//! whole server stops with every thread in futex wait. That is what froze the sandbox during the
//! first bot login burst.
//!
//! [`lock_yielding`] takes the lock at once when it is free. When it is contended and the caller is
//! a multi-thread runtime worker, it waits inside `block_in_place`, which hands the worker's core
//! to another thread first, so the runtime keeps polling I/O and the holder can finish.

use parking_lot::{Mutex, MutexGuard};
use tokio::runtime::{Handle, RuntimeFlavor};

/// Locks `mutex`, waiting off the runtime's worker pool when the lock is contended.
pub(crate) fn lock_yielding<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    if let Some(guard) = mutex.try_lock() {
        return guard;
    }
    let on_multi_thread_runtime = Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread);
    if on_multi_thread_runtime {
        tokio::task::block_in_place(|| mutex.lock())
    } else {
        mutex.lock()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn free_lock_is_taken_off_any_runtime() {
        let mutex = Mutex::new(1);
        *lock_yielding(&mutex) += 1;
        assert_eq!(*mutex.lock(), 2);
    }

    #[test]
    fn contended_lock_on_every_worker_still_lets_io_finish() {
        // Two workers. The holder keeps the lock while it waits on a timer (standing in for a
        // database read that needs the runtime's drivers); every other task meets the held lock.
        // With a plain `lock()` the waiters would park both workers and the timer would never fire.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime");
        let mutex = Arc::new(Mutex::new(0_u32));
        runtime.block_on(async {
            let holder = {
                let mutex = Arc::clone(&mutex);
                tokio::spawn(async move {
                    let mut guard = lock_yielding(&mutex);
                    tokio::task::block_in_place(|| {
                        Handle::current().block_on(tokio::time::sleep(Duration::from_millis(100)));
                    });
                    *guard += 1;
                })
            };
            tokio::time::sleep(Duration::from_millis(10)).await;
            let waiters: Vec<_> = (0..4)
                .map(|_| {
                    let mutex = Arc::clone(&mutex);
                    tokio::spawn(async move {
                        *lock_yielding(&mutex) += 1;
                    })
                })
                .collect();
            tokio::time::timeout(Duration::from_secs(10), async {
                holder.await.expect("holder");
                for waiter in waiters {
                    waiter.await.expect("waiter");
                }
            })
            .await
            .expect("lock waiters starved the runtime");
        });
        assert_eq!(*mutex.lock(), 5);
    }
}
