use store::engine::MetricsSnapshot;

const BASIS_POINTS_PER_PERCENT: u64 = 100;

pub fn engine_metrics_label(metrics: &MetricsSnapshot) -> String {
    if metrics.enqueue_to_durable.samples == 0 && metrics.write_conflicts == 0 {
        return super::engine_metrics_idle(metrics.queue_depth);
    }
    let conflicts = metrics.conflict_rate_basis_points();
    let (whole, fraction) =
        (conflicts / BASIS_POINTS_PER_PERCENT, conflicts % BASIS_POINTS_PER_PERCENT);
    super::engine_metrics_busy(
        metrics.queue_depth,
        metrics.lock_wait.p50_micros,
        metrics.lock_wait.p99_micros,
        metrics.enqueue_to_durable.p50_micros,
        metrics.enqueue_to_durable.p99_micros,
        format_args!("{whole}.{fraction:02}"),
    )
}
