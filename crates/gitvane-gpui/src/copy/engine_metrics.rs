use store::engine::MetricsSnapshot;

const BASIS_POINTS_PER_PERCENT: u64 = 100;

pub const ENGINE_METRICS_REFRESH_FAILED: &str = "Could not read the storage engine metrics.";
pub const ENGINE_METRICS_TITLE: &str = "Storage engine: queue depth, commit lock wait, enqueue-to-durable latency and write conflicts.";

pub fn engine_metrics_label(metrics: &MetricsSnapshot) -> String {
    if metrics.enqueue_to_durable.samples == 0 && metrics.write_conflicts == 0 {
        return format!("Engine queue {} \u{b7} no writes since start", metrics.queue_depth);
    }
    let conflicts = metrics.conflict_rate_basis_points();
    format!(
        "Engine queue {} \u{b7} lock p50 {}us p99 {}us \u{b7} durable p50 {}us p99 {}us \u{b7} conflicts {}.{:02}%",
        metrics.queue_depth,
        metrics.lock_wait.p50_micros,
        metrics.lock_wait.p99_micros,
        metrics.enqueue_to_durable.p50_micros,
        metrics.enqueue_to_durable.p99_micros,
        conflicts / BASIS_POINTS_PER_PERCENT,
        conflicts % BASIS_POINTS_PER_PERCENT,
    )
}
