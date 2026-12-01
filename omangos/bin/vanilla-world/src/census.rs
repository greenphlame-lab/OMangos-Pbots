//! The always-on 30 s memory census: one structured INFO line per tick with the process's memory
//! shape and every known unbounded-queue depth.
//!
//! Purpose-built for OOM forensics — prod ships logs (not metrics) to Loki, so this line **is** the
//! retroactive growth curve when a kill happens: which of `vm`/`rss` grew, whether jemalloc
//! `retained`/`mapped` (address-space bloat) or `allocated` (a live leak) drove it, and which queue
//! — a persist shard, a map command bus, or one session's outbound channel — was the one growing.
//! Deliberately independent of the `metrics`/`inspect` cargo features and of the map tasks
//! themselves: everything here is `/proc` reads, jemalloc mallctl stats, and relaxed atomic loads,
//! so a wedged map task cannot silence the census (its staleness IS the signal).

use std::time::Duration;

use world_core::world::WorldHandle;

/// Census cadence. Matches `tick_metrics::REPORT_INTERVAL` so the memory line and the per-map
/// latency lines interleave 1:1 in the logs.
const CENSUS_INTERVAL: Duration = Duration::from_secs(30);

/// Runs until `shutdown` flips, emitting one census line per interval. Spawned as a detached
/// metric task (like `track_uptime`); its exit never brings the server down.
pub async fn run(
    world: WorldHandle,
    pool: sqlx::PgPool,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut ticker = tokio::time::interval(CENSUS_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ticker.tick() => emit(&world, &pool).await,
            _ = shutdown.changed() => break,
        }
    }
}

/// Gathers and logs one census line.
async fn emit(world: &WorldHandle, pool: &sqlx::PgPool) {
    let proc_status = read_proc_status().unwrap_or_default();
    let jemalloc = read_jemalloc().unwrap_or_default();

    let persist = world_core::persist::queue_depths();
    let persist_total: usize = persist.iter().sum();
    let persist_max_shard = persist.iter().copied().max().unwrap_or(0);

    let maps = world.map_queue_stats().await;
    let map_queue_total: usize = maps.iter().map(|m| m.queue_depth).sum();
    let worst_map = maps.iter().max_by_key(|m| m.queue_depth);
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX);
    // Only maps that have completed a first tick count toward staleness; a map still loading would
    // otherwise read as stalled-since-1970.
    let map_tick_stalest_ms = maps
        .iter()
        .filter(|m| m.last_tick_ms > 0)
        .map(|m| now_ms.saturating_sub(m.last_tick_ms))
        .max()
        .unwrap_or(0);

    let sessions = world_core::session_channel::outbound_stats();

    tracing::info!(
        vm_mib = proc_status.vm_size_mib,
        rss_mib = proc_status.vm_rss_mib,
        threads = proc_status.threads,
        jm_allocated_mib = jemalloc.allocated,
        jm_resident_mib = jemalloc.resident,
        jm_mapped_mib = jemalloc.mapped,
        jm_retained_mib = jemalloc.retained,
        persist_total,
        persist_max_shard,
        db_pool_size = pool.size(),
        db_pool_idle = pool.num_idle(),
        map_queue_total,
        map_queue_max = worst_map.map_or(0, |m| m.queue_depth),
        map_queue_max_map = worst_map.map_or(0, |m| m.map_id),
        map_queue_max_inst = worst_map.map_or(0, |m| m.instance_id),
        map_tick_stalest_ms,
        out_queued_total = sessions.total,
        out_max = sessions.max_depth,
        out_max_account = sessions.max_account,
        out_max_kind = sessions.max_kind,
        "memory census"
    );
}

/// The process fields the census reads from `/proc/self/status`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ProcStatus {
    /// Virtual address space, MiB (`VmSize`).
    vm_size_mib: u64,
    /// Resident set, MiB (`VmRSS`).
    vm_rss_mib: u64,
    /// OS thread count (`Threads`).
    threads: u64,
}

/// Reads `/proc/self/status`. `None` off-Linux or on read failure — the census line then reports
/// zeros rather than not appearing.
fn read_proc_status() -> Option<ProcStatus> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_proc_status(&status)
}

/// Parses the `VmSize`/`VmRSS`/`Threads` lines out of a `/proc/self/status` blob (values in kB for
/// the Vm fields, a bare count for `Threads`).
fn parse_proc_status(status: &str) -> Option<ProcStatus> {
    let mut out = ProcStatus::default();
    for line in status.lines() {
        let mut fields = line.split_whitespace();
        let (Some(key), Some(value)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Ok(value) = value.parse::<u64>() else {
            continue;
        };
        match key {
            "VmSize:" => out.vm_size_mib = value / 1024,
            "VmRSS:" => out.vm_rss_mib = value / 1024,
            "Threads:" => out.threads = value,
            _ => {}
        }
    }
    (out.vm_size_mib > 0 || out.threads > 0).then_some(out)
}

/// The jemalloc stats the census reads. All fields are MiB.
#[derive(Debug, Default, Clone, Copy)]
struct JemallocSnapshot {
    /// Bytes the application has allocated and not freed — a rising line here is a live leak.
    allocated: u64,
    /// Physically-resident pages jemalloc holds (dirty + active).
    resident: u64,
    /// Address space jemalloc has mapped.
    mapped: u64,
    /// Address space jemalloc retains after unmapping-in-name-only (`retain:true` never munmaps) —
    /// a rising line here with flat `allocated` is fragmentation/VA bloat, not a leak.
    retained: u64,
}

/// Reads jemalloc's allocated/resident/mapped/retained via the stats mallctls (epoch-advanced, as
/// the counters only refresh on advance). `None` on any mallctl error. Compiled out under
/// `dhat-heap`, where the linked jemalloc is not the global allocator and its stats would lie.
#[cfg(not(feature = "dhat-heap"))]
fn read_jemalloc() -> Option<JemallocSnapshot> {
    use tikv_jemalloc_ctl::{epoch, stats};

    const MIB: u64 = 1024 * 1024;
    epoch::advance().ok()?;
    Some(JemallocSnapshot {
        allocated: u64::try_from(stats::allocated::read().ok()?).unwrap_or(u64::MAX) / MIB,
        resident: u64::try_from(stats::resident::read().ok()?).unwrap_or(u64::MAX) / MIB,
        mapped: u64::try_from(stats::mapped::read().ok()?).unwrap_or(u64::MAX) / MIB,
        retained: u64::try_from(stats::retained::read().ok()?).unwrap_or(u64::MAX) / MIB,
    })
}

/// Under `dhat-heap` the jemalloc stats are meaningless (dhat owns the global allocator); the
/// census reports zeros.
#[cfg(feature = "dhat-heap")]
fn read_jemalloc() -> Option<JemallocSnapshot> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_three_status_fields() {
        let blob = "Name:\tvanilla-world\nVmSize:\t 50331648 kB\nVmRSS:\t  4718592 kB\n\
                    Threads:\t42\nVoluntary_ctxt_switches:\t7\n";
        let parsed = parse_proc_status(blob).expect("parses");
        assert_eq!(
            parsed,
            ProcStatus {
                vm_size_mib: 49152,
                vm_rss_mib: 4608,
                threads: 42,
            }
        );
    }

    #[test]
    fn an_unrecognisable_blob_parses_to_none() {
        assert!(parse_proc_status("nothing useful here\n").is_none());
    }

    /// The live `/proc/self/status` parses on Linux (where both prod and the soak run).
    #[test]
    #[cfg(target_os = "linux")]
    fn reads_the_live_proc_status() {
        let live = read_proc_status().expect("linux always has /proc/self/status");
        assert!(live.vm_size_mib > 0);
        assert!(live.threads > 0);
    }
}
