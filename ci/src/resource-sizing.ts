const GIB = 1024 ** 3
const RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES = 2 * GIB
const VERIFY_LANE_PROCESS_RESERVE_BYTES = GIB
const DEFAULT_CAPACITY_DIVISOR = 2
const UNVERIFIED_ENGINE_CARGO_JOBS = 1
const UNVERIFIED_ENGINE_LANES = 1
export const AUTO_SIZING = -1

export type EngineCapacity = { cpu_count: number; memory_bytes: number; engine_capacity_verified: boolean }
export type GateSizing = { cargoJobs: number; laneConcurrency: number }

function positiveSafeInteger(value: unknown, name: string): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive safe integer`)
  }
  return value
}

export function sizeGate(
  capacity: EngineCapacity,
  cargoJobsOverride: number = AUTO_SIZING,
  lanesOverride: number = AUTO_SIZING,
  laneCount = 1,
  rustLaneCount = 1,
): GateSizing {
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  const lanes = positiveSafeInteger(laneCount, 'Lane count')
  const rustLanes = positiveSafeInteger(rustLaneCount, 'Rust lane count')
  if (rustLanes > lanes) throw new Error('Rust lane count exceeds lane count')
  if (typeof capacity.engine_capacity_verified !== 'boolean') throw new Error('Engine capacity verification is missing')
  for (const [name, value] of [['Cargo jobs override', cargoJobsOverride], ['Gate lanes override', lanesOverride]] as const) {
    if (!Number.isSafeInteger(value) || (value !== AUTO_SIZING && value <= 0)) {
      throw new Error(`${name} must be a positive safe integer`)
    }
  }
  if (lanesOverride > lanes) throw new Error('Gate lanes override exceeds lane count')
  const availableCpus = Math.max(1, Math.floor(cpus / DEFAULT_CAPACITY_DIVISOR))
  const availableMemory = Math.max(RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES, Math.floor(memory / DEFAULT_CAPACITY_DIVISOR))
  const autoJobsCap = capacity.engine_capacity_verified ? availableCpus : UNVERIFIED_ENGINE_CARGO_JOBS
  const autoLanesCap = capacity.engine_capacity_verified ? lanes : UNVERIFIED_ENGINE_LANES
  const requestedLanes = lanesOverride === AUTO_SIZING ? autoLanesCap : lanesOverride
  const requestedJobs = cargoJobsOverride === AUTO_SIZING ? autoJobsCap : cargoJobsOverride
  let best: GateSizing = { cargoJobs: 1, laneConcurrency: 1 }
  for (let activeLanes = 1; activeLanes <= requestedLanes; activeLanes += 1) {
    const activeRustLanes = Math.min(activeLanes, rustLanes)
    const memoryJobs = Math.floor((availableMemory - activeLanes * VERIFY_LANE_PROCESS_RESERVE_BYTES)
      / (activeRustLanes * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES))
    const cpuJobs = Math.floor(availableCpus / activeRustLanes)
    const jobs = Math.max(1, Math.min(requestedJobs, memoryJobs, cpuJobs))
    if (cargoJobsOverride !== AUTO_SIZING && jobs < cargoJobsOverride) continue
    if (lanesOverride !== AUTO_SIZING && activeLanes < lanesOverride) continue
    if (jobs * activeRustLanes * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES
      + activeLanes * VERIFY_LANE_PROCESS_RESERVE_BYTES > availableMemory) continue
    if (jobs * activeRustLanes > availableCpus) continue
    const bestRustLanes = Math.min(best.laneConcurrency, rustLanes)
    if (activeRustLanes > bestRustLanes
      || (activeRustLanes === bestRustLanes && jobs > best.cargoJobs)
      || (activeRustLanes === bestRustLanes && jobs === best.cargoJobs
        && activeLanes > best.laneConcurrency)) best = { cargoJobs: jobs, laneConcurrency: activeLanes }
  }
  if (cargoJobsOverride !== AUTO_SIZING && best.cargoJobs < cargoJobsOverride) {
    throw new Error('Cargo jobs override exceeds the available engine budget')
  }
  if (lanesOverride !== AUTO_SIZING && best.laneConcurrency < lanesOverride) {
    throw new Error('Gate lanes override exceeds the available engine budget')
  }
  return best
}
