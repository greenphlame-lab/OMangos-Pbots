//! Bridge for driving async DB work from the synchronous playerbot host seams.
//!
//! The host worlds (`item_world`, `random_factory_world`, `random_mgr_world`, `event_store`, …) are
//! reached from two kinds of thread:
//!
//! * the dedicated bot-manager thread and the login worker thread — plain OS threads with no current
//!   Tokio runtime, where [`Handle::block_on`] is correct;
//! * a map-task tick on a Tokio worker — where [`Handle::block_on`] panics ("Cannot start a runtime
//!   from within a runtime"), because the worker is already driving the async scheduler.
//!
//! [`block_anywhere`] picks the right strategy for the calling thread, so a host world can be reached
//! from either context without the caller knowing which.

use std::future::Future;

use tokio::runtime::Handle;

/// Run `fut` to completion regardless of the calling thread's relationship to the runtime.
///
/// [`Handle::try_current`] is `Ok` inside the runtime (a worker or a `spawn_blocking` thread) and
/// `Err` on the plain manager/login threads — exactly the split we need: inside the runtime we wrap
/// with [`tokio::task::block_in_place`] (which frees the worker to block) before blocking; outside it
/// we block directly.
pub fn block_anywhere<F: Future>(rt: &Handle, fut: F) -> F::Output {
    if Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| rt.block_on(fut))
    } else {
        rt.block_on(fut)
    }
}
