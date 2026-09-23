const GIB = 1024 ** 3
const RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES = 2 * GIB
const VERIFY_LANE_PROCESS_RESERVE_BYTES = GIB
const ENGINE_CPU_HEADROOM = 2
const ENGINE_MEMORY_HEADROOM_BYTES = 2 * GIB
export const AUTO_SIZING = -1

export type EngineCapacity = { cpu_count: number; memory_bytes: number }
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
  for (const [name, value] of [['Cargo jobs override', cargoJobsOverride], ['Gate lanes override', lanesOverride]] as const) {
    if (!Number.isSafeInteger(value) || (value !== AUTO_SIZING && value <= 0)) {
      throw new Error(`${name} must be a positive safe integer`)
    }
  }
  const availableCpus = Math.max(1, cpus - ENGINE_CPU_HEADROOM)
  const availableMemory = memory - ENGINE_MEMORY_HEADROOM_BYTES
  const requestedLanes = lanesOverride === AUTO_SIZING ? lanes : Math.min(lanesOverride, lanes)
  const requestedJobs = cargoJobsOverride === AUTO_SIZING ? availableCpus : cargoJobsOverride
  let best: GateSizing | undefined
  for (let activeLanes = 1; activeLanes <= requestedLanes; activeLanes += 1) {
    const activeRustLanes = Math.min(activeLanes, rustLanes)
    const memoryJobs = Math.floor((availableMemory - activeLanes * VERIFY_LANE_PROCESS_RESERVE_BYTES)
      / (activeLanes * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES))
    const cpuJobs = Math.floor(availableCpus / activeRustLanes)
    const jobs = Math.min(requestedJobs, memoryJobs, cpuJobs)
    if (jobs < 1) continue
    if (cargoJobsOverride !== AUTO_SIZING && jobs < cargoJobsOverride) continue
    if (lanesOverride !== AUTO_SIZING && activeLanes < requestedLanes) continue
    if (jobs * activeLanes * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES
      + activeLanes * VERIFY_LANE_PROCESS_RESERVE_BYTES > availableMemory) continue
    const bestRustLanes = best === undefined ? 0 : Math.min(best.laneConcurrency, rustLanes)
    if (activeRustLanes > bestRustLanes
      || (activeRustLanes === bestRustLanes && best !== undefined && jobs > best.cargoJobs)
      || (activeRustLanes === bestRustLanes && best !== undefined && jobs === best.cargoJobs
        && activeLanes > best.laneConcurrency)) best = { cargoJobs: jobs, laneConcurrency: activeLanes }
  }
  if (best === undefined) throw new Error('Engine CPU or memory budget cannot fit the requested verification lanes and jobs')
  return best
}
