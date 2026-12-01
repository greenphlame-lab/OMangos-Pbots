//! sqlx connection-pool gauges, refreshed by the sampler.

use metrics::gauge;
use sqlx::PgPool;

/// Publishes the pool gauges: `db_pool_size` and `db_pool_connections{state=idle|in_use}`.
///
/// `Pool::size()`/`num_idle()` are plain atomic reads, safe at every sampler tick.
#[expect(
    clippy::cast_precision_loss,
    reason = "pool sizes are tiny (tens of connections), far below f64's 2^53 exact-integer limit"
)]
pub fn record_pool(pool: &PgPool) {
    let size = f64::from(pool.size());
    let idle = pool.num_idle() as f64;
    gauge!("db_pool_size").set(size);
    gauge!("db_pool_connections", "state" => "idle").set(idle);
    gauge!("db_pool_connections", "state" => "in_use").set((size - idle).max(0.0));
}
