use super::group_thousands;

const TARGET_INTERVALS: u64 = 4;
const NICE_STEPS: [u64; 3] = [1, 2, 5];
const DECADE: u64 = 10;
const FLOOR_PEAK: u64 = 1;
pub const SPARK_BUCKETS: usize = 24;

#[derive(Debug, Clone, PartialEq)]
pub struct AxisTick {
    pub fraction: f32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub max: u64,
    pub ticks: Vec<AxisTick>,
}

fn nice_step(peak: u64) -> u64 {
    let raw = peak.div_ceil(TARGET_INTERVALS);
    let mut decade = 1;
    loop {
        if let Some(step) = NICE_STEPS.iter().map(|base| base * decade).find(|step| *step >= raw) {
            return step;
        }
        decade *= DECADE;
    }
}

pub fn nice_axis(peak: u64) -> Axis {
    let peak = peak.max(FLOOR_PEAK);
    let step = nice_step(peak);
    let max = peak.div_ceil(step) * step;
    let ticks = (0..=max / step)
        .map(|index| {
            let value = index * step;
            AxisTick { fraction: value as f32 / max as f32, label: group_thousands(value) }
        })
        .collect();
    Axis { max, ticks }
}

pub fn axis_fraction(value: u64, axis: &Axis) -> f32 {
    value as f32 / axis.max as f32
}

pub fn sparkline(points: &[(i64, u64)]) -> Vec<f32> {
    let (Some(first), Some(last)) =
        (points.iter().map(|(day, _)| *day).min(), points.iter().map(|(day, _)| *day).max())
    else {
        return Vec::new();
    };
    let span = (last - first + 1) as usize;
    let mut buckets = [0u64; SPARK_BUCKETS];
    for (day, value) in points {
        let index = ((day - first) as usize * SPARK_BUCKETS / span).min(SPARK_BUCKETS - 1);
        buckets[index] += value;
    }
    let peak = buckets.iter().copied().max().unwrap_or(0).max(FLOOR_PEAK);
    buckets.iter().map(|value| *value as f32 / peak as f32).collect()
}
