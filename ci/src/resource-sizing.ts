const GIB = 1024 ** 3
const RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES = GIB
const OPTIMIZED_TEST_JOB_PEAK_MEMORY_BUDGET_BYTES = 2 * GIB
const RELEASE_LTO_JOB_PEAK_MEMORY_BUDGET_BYTES = 4 * GIB
const MAX_CONCURRENT_RUST_TESTS = 8
const VERIFY_LANE_PROCESS_RESERVE_BYTES = GIB
const MIN_CARGO_JOBS_PER_LANE = 3
const ENGINE_CPU_HEADROOM = 2
const ENGINE_MEMORY_HEADROOM_BYTES = GIB
export const AUTO_SIZING = 0
const DEFAULT_LANE_NAME = 'rust'
const SHARED_TARGET_CARGO_LANE = 'gitCredentialAttributes'

export type EngineCapacity = { cpu_count: number; memory_bytes: number }
export type GateSizing = { cargoJobs: number; laneConcurrency: number }

function positiveSafeInteger(value: unknown, name: string): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive safe integer`)
  }
  return value
}

function concurrentCargoLanes(laneNames: readonly string[], cargoLaneNames: ReadonlySet<string>): number {
  return new Set(laneNames.filter(name => cargoLaneNames.has(name))
    .map(name => name === SHARED_TARGET_CARGO_LANE ? DEFAULT_LANE_NAME : name)).size
}

function cargoProcesses(laneNames: readonly string[], cargoLaneNames: ReadonlySet<string>, extraCargoProcesses: ReadonlyMap<string, number>): number {
  return concurrentCargoLanes(laneNames, cargoLaneNames)
    + laneNames.reduce((total, name) => total + (extraCargoProcesses.get(name) ?? 0), 0)
}

export function sizeGate(
  capacity: EngineCapacity,
  cargoJobsOverride: number = AUTO_SIZING,
  lanesOverride: number = AUTO_SIZING,
  laneNames: readonly string[] = [DEFAULT_LANE_NAME],
  cargoLaneNames: ReadonlySet<string> = new Set([DEFAULT_LANE_NAME]),
  extraCargoProcesses: ReadonlyMap<string, number> = new Map(),
): GateSizing {
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  const lanes = positiveSafeInteger(laneNames.length, 'Lane count')
  if (new Set(laneNames).size !== lanes) throw new Error('Lane names must be unique')
  if (!laneNames.some(name => cargoLaneNames.has(name))) throw new Error('Verification requires a Cargo lane')
  for (const [name, value] of [['Cargo jobs override', cargoJobsOverride], ['Gate lanes override', lanesOverride]] as const) {
    if (!Number.isSafeInteger(value) || value < AUTO_SIZING) {
      throw new Error(`${name} must be a non-negative safe integer`)
    }
  }
  const availableCpus = Math.max(1, cpus - ENGINE_CPU_HEADROOM)
  const availableMemory = memory - ENGINE_MEMORY_HEADROOM_BYTES
  const requestedLanes = lanesOverride === AUTO_SIZING ? lanes : Math.min(lanesOverride, lanes)
  const requestedJobs = cargoJobsOverride === AUTO_SIZING ? availableCpus : cargoJobsOverride
  let best: GateSizing | undefined
  for (let activeLanes = 1; activeLanes <= requestedLanes; activeLanes += 1) {
    const activeRustLanes = cargoProcesses(laneNames.slice(0, activeLanes), cargoLaneNames, extraCargoProcesses)
    if (activeRustLanes === 0) continue
    const memoryProcesses = activeLanes + activeRustLanes - concurrentCargoLanes(laneNames.slice(0, activeLanes), cargoLaneNames)
    const memoryJobs = Math.floor((availableMemory - memoryProcesses * VERIFY_LANE_PROCESS_RESERVE_BYTES)
      / (memoryProcesses * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES))
    const cpuJobs = Math.floor(availableCpus / activeRustLanes)
    const jobs = Math.min(requestedJobs, memoryJobs, cpuJobs)
    if (jobs < 1) continue
    if (cargoJobsOverride !== AUTO_SIZING && jobs < cargoJobsOverride) continue
    if (lanesOverride !== AUTO_SIZING && activeLanes < requestedLanes) continue
    if (jobs * memoryProcesses * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES
      + memoryProcesses * VERIFY_LANE_PROCESS_RESERVE_BYTES > availableMemory) continue
    const throughput = jobs * activeRustLanes
    const bestThroughput = best === undefined ? 0 : best.cargoJobs
      * cargoProcesses(laneNames.slice(0, best.laneConcurrency), cargoLaneNames, extraCargoProcesses)
    const meetsJobFloor = jobs >= MIN_CARGO_JOBS_PER_LANE
    const bestMeetsJobFloor = best !== undefined && best.cargoJobs >= MIN_CARGO_JOBS_PER_LANE
    const preferred = meetsJobFloor !== bestMeetsJobFloor
      ? meetsJobFloor
      : throughput > bestThroughput
        || (throughput === bestThroughput && best !== undefined && activeLanes > best.laneConcurrency)
    if (preferred) {
      best = { cargoJobs: jobs, laneConcurrency: activeLanes }
    }
  }
  if (best === undefined) throw new Error('Engine CPU or memory budget cannot fit the requested verification lanes and jobs')
  return best
}

export function sizeReleaseBuild(capacity: EngineCapacity): number {
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  const availableCpus = Math.max(1, cpus - ENGINE_CPU_HEADROOM)
  const availableMemory = memory - ENGINE_MEMORY_HEADROOM_BYTES - VERIFY_LANE_PROCESS_RESERVE_BYTES
  const memoryJobs = Math.floor(availableMemory / RELEASE_LTO_JOB_PEAK_MEMORY_BUDGET_BYTES)
  const jobs = Math.min(memoryJobs, availableCpus)
  if (jobs < 1) {
    throw new Error('Engine CPU or memory budget cannot fit the requested release build jobs')
  }
  return jobs
}

export function sizeRustTestThreads(cargoJobs: number, concurrentShards: number = 1): number {
  const jobs = positiveSafeInteger(cargoJobs, 'Cargo jobs')
  const shards = positiveSafeInteger(concurrentShards, 'Concurrent test shards')
  const budget = Math.min(jobs, MAX_CONCURRENT_RUST_TESTS)
  if (shards > budget) throw new Error('Concurrent test shards exceed the test worker budget')
  return Math.floor(budget / shards)
}

export function sizeOptimizedTestJobs(gateCargoJobs: number, capacity: EngineCapacity): number {
  const jobs = positiveSafeInteger(gateCargoJobs, 'Gate Cargo jobs')
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  const availableCpus = Math.max(1, cpus - ENGINE_CPU_HEADROOM)
  const availableMemory = memory - ENGINE_MEMORY_HEADROOM_BYTES - VERIFY_LANE_PROCESS_RESERVE_BYTES
  const memoryJobs = Math.floor(availableMemory / OPTIMIZED_TEST_JOB_PEAK_MEMORY_BUDGET_BYTES)
  const optimizedJobs = Math.floor(jobs * RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES / OPTIMIZED_TEST_JOB_PEAK_MEMORY_BUDGET_BYTES)
  const boundedJobs = Math.min(Math.max(1, optimizedJobs), memoryJobs, availableCpus)
  if (boundedJobs < 1) {
    throw new Error('Engine CPU or memory budget cannot fit the requested optimized test job')
  }
  return boundedJobs
}
