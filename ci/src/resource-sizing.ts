const GIB = 1024 ** 3
const RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES = 2 * GIB
const CPU_CORES_RESERVED_PER_LANE = 2
const VERIFY_LANE_PEAK_MEMORY_BUDGET_BYTES = 5 * GIB
const VERIFY_LANE_PROCESS_RESERVE_BYTES = VERIFY_LANE_PEAK_MEMORY_BUDGET_BYTES
  - CPU_CORES_RESERVED_PER_LANE * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES

export type EngineCapacity = { cpu_count: number; memory_bytes: number }
export type GateSizing = { cargoJobs: number; laneConcurrency: number }

function positiveSafeInteger(value: unknown, name: string): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive safe integer`)
  }
  return value as number
}

export function sizeGate(capacity: EngineCapacity, cargoJobsOverride = 0, lanesOverride = 0): GateSizing {
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  for (const [name, value] of [['Cargo jobs override', cargoJobsOverride], ['Gate lanes override', lanesOverride]] as const) {
    if (!Number.isSafeInteger(value) || value < 0) throw new Error(`${name} must be a nonnegative safe integer`)
  }
  const jobsPerLane = cargoJobsOverride || CPU_CORES_RESERVED_PER_LANE
  const memoryPerLane = VERIFY_LANE_PROCESS_RESERVE_BYTES + jobsPerLane * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES
  const laneConcurrency = lanesOverride || Math.max(1, Math.min(
    Math.floor(cpus / jobsPerLane), Math.floor(memory / memoryPerLane),
  ))
  const cargoJobs = cargoJobsOverride || Math.max(1, Math.min(
    Math.floor(cpus / laneConcurrency),
    Math.floor((memory / laneConcurrency - VERIFY_LANE_PROCESS_RESERVE_BYTES) / RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES),
  ))
  return { cargoJobs, laneConcurrency }
}
