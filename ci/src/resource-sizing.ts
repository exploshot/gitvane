import { GIT_CREDENTIAL_ATTRIBUTES_LANE, RUST_LANE } from './verify-lane-names.ts'

const GIB = 1024 ** 3
// Measured maximum RSS of one rustc is 2.15 GiB, so a job is budgeted at 2 GiB.
const RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES = 2 * GIB
const RELEASE_LINK_THREAD_MEMORY_BUDGET_BYTES = GIB
// A 10.7 GiB lease was killed building gitvane-gpui with 2 threads
// The daemon peaked at 3.74 GiB with 4 threads, gv is taken from it
// The gitvane-gpui program peaked at 5.15 GiB with 2 threads
const HEAVY_RUSTC_THREAD_MEMORY_BUDGET_BYTES: Record<string, number> = {
  'gitvane-gpui': 5 * GIB,
  'gitvane-gpui/bin': 2.75 * GIB,
  'gitvane-cli': 1.25 * GIB,
  'gitvane-daemon': 1.25 * GIB,
}
const MAX_CONCURRENT_RUST_TESTS = 8
const HEAVIEST_TEST_PACKAGE = 'engine-git'
const HEAVIEST_TEST_PACKAGE_EXTRA_THREADS = 1
const VERIFY_LANE_PROCESS_RESERVE_BYTES = GIB
const MIN_CARGO_JOBS_PER_LANE = 3
const SHARED_CARGO_PROCESSES = 2
const MIN_SHARED_RUSTC_TOKENS = 4
const ENGINE_CPU_HEADROOM = 2
const ENGINE_MEMORY_HEADROOM_BYTES = GIB
export const AUTO_SIZING = 0

export type EngineCapacity = { cpu_count: number; memory_bytes: number; lease_slots: number; lease_memory_bytes?: number }
export type GateSizing = { cargoJobs: number; laneConcurrency: number; cargoConcurrency: number }

function positiveSafeInteger(value: unknown, name: string): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive safe integer`)
  }
  return value
}

function leaseBudget(capacity: EngineCapacity): Pick<EngineCapacity, 'cpu_count' | 'memory_bytes'> {
  const cpus = positiveSafeInteger(capacity.cpu_count, 'Engine CPU count')
  const memory = positiveSafeInteger(capacity.memory_bytes, 'Engine memory bytes')
  const slots = positiveSafeInteger(capacity.lease_slots, 'Broker engine slots')
  const leaseMemory = capacity.lease_memory_bytes === undefined
    ? Math.floor((memory - ENGINE_MEMORY_HEADROOM_BYTES) / slots)
    : positiveSafeInteger(capacity.lease_memory_bytes, 'Lease memory bytes')
  return { cpu_count: Math.max(1, cpus - ENGINE_CPU_HEADROOM), memory_bytes: leaseMemory }
}

export function sizeTestWorkers(capacity: EngineCapacity): number {
  const slots = positiveSafeInteger(capacity.lease_slots, 'Broker engine slots')
  return Math.ceil(leaseBudget(capacity).cpu_count / slots)
}

export function sizePackageTestJobs(capacity: EngineCapacity): number {
  return leaseBudget(capacity).cpu_count
}

function concurrentCargoLanes(laneNames: readonly string[], cargoLaneNames: ReadonlySet<string>): number {
  return new Set(laneNames.filter(name => cargoLaneNames.has(name))
    .map(name => name === GIT_CREDENTIAL_ATTRIBUTES_LANE ? RUST_LANE : name)).size
}

function cargoProcesses(laneNames: readonly string[], cargoLaneNames: ReadonlySet<string>, extraCargoProcesses: ReadonlyMap<string, number>): number {
  return concurrentCargoLanes(laneNames, cargoLaneNames)
    + laneNames.reduce((total, name) => total + (extraCargoProcesses.get(name) ?? 0), 0)
}

export function sizeGate(
  capacity: EngineCapacity,
  cargoJobsOverride: number = AUTO_SIZING,
  lanesOverride: number = AUTO_SIZING,
  laneNames: readonly string[] = [RUST_LANE],
  cargoLaneNames: ReadonlySet<string> = new Set([RUST_LANE]),
  extraCargoProcesses: ReadonlyMap<string, number> = new Map(),
): GateSizing {
  const { cpu_count: availableCpus, memory_bytes: availableMemory } = leaseBudget(capacity)
  const lanes = positiveSafeInteger(laneNames.length, 'Lane count')
  if (new Set(laneNames).size !== lanes) throw new Error('Lane names must be unique')
  if (!laneNames.some(name => cargoLaneNames.has(name))) throw new Error('Verification requires a Cargo lane')
  for (const [name, value] of [['Cargo jobs override', cargoJobsOverride], ['Gate lanes override', lanesOverride]] as const) {
    if (!Number.isSafeInteger(value) || value < AUTO_SIZING) {
      throw new Error(`${name} must be a non-negative safe integer`)
    }
  }
  const requestedLanes = lanesOverride === AUTO_SIZING ? lanes : Math.min(lanesOverride, lanes)
  const requestedJobs = cargoJobsOverride === AUTO_SIZING ? availableCpus : cargoJobsOverride
  let best: GateSizing | undefined
  for (let activeLanes = 1; activeLanes <= requestedLanes; activeLanes += 1) {
    const plannedProcesses = cargoProcesses(laneNames.slice(0, activeLanes), cargoLaneNames, extraCargoProcesses)
    const activeCargoLanes = concurrentCargoLanes(laneNames.slice(0, activeLanes), cargoLaneNames)
    const nonCargoLanes = activeLanes - activeCargoLanes
    const maxRustLanes = Math.min(plannedProcesses, availableCpus,
      Math.floor((availableMemory - nonCargoLanes * VERIFY_LANE_PROCESS_RESERVE_BYTES)
        / (VERIFY_LANE_PROCESS_RESERVE_BYTES + RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES)))
    for (let activeRustLanes = Math.max(1, activeCargoLanes); activeRustLanes <= maxRustLanes; activeRustLanes += 1) {
      const memoryProcesses = nonCargoLanes + activeRustLanes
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
      const bestThroughput = best === undefined ? 0 : best.cargoJobs * best.cargoConcurrency
      const meetsJobFloor = jobs >= MIN_CARGO_JOBS_PER_LANE
      const bestMeetsJobFloor = best !== undefined && best.cargoJobs >= MIN_CARGO_JOBS_PER_LANE
      const preferred = meetsJobFloor !== bestMeetsJobFloor
        ? meetsJobFloor
        : throughput > bestThroughput
          || (throughput === bestThroughput && best !== undefined
            && (activeLanes > best.laneConcurrency
              || (activeLanes === best.laneConcurrency && activeRustLanes > best.cargoConcurrency)))
      if (preferred) {
        best = { cargoJobs: jobs, laneConcurrency: activeLanes, cargoConcurrency: activeRustLanes }
      }
    }
  }
  if (best === undefined) throw new Error('Engine CPU or memory budget cannot fit the requested verification lanes and jobs')
  return best
}

export function sizeRustcTokens(capacity: EngineCapacity, sizing: GateSizing, cargoProcesses: number = SHARED_CARGO_PROCESSES): number | undefined {
  const rustcBytes = leaseBudget(capacity).memory_bytes - cargoProcesses * VERIFY_LANE_PROCESS_RESERVE_BYTES
  const tokens = Math.min(sizing.cargoJobs, Math.floor(rustcBytes / RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES))
  return sizing.cargoConcurrency > 1 || tokens < MIN_SHARED_RUSTC_TOKENS ? undefined : tokens
}

export type ReleaseSizing = { cargoJobs: number, linkJobs: number }

export function sizeReleaseBuild(capacity: EngineCapacity, requestedJobs: number = AUTO_SIZING): ReleaseSizing {
  const { cpu_count: availableCpus, memory_bytes: availableMemory } = leaseBudget(capacity)
  const jobsWithin = (budget: number): number => Math.min(Math.floor((availableMemory - VERIFY_LANE_PROCESS_RESERVE_BYTES) / budget), availableCpus)
  const jobCap = requestedJobs === AUTO_SIZING ? availableCpus : positiveSafeInteger(requestedJobs, 'Cargo jobs override')
  const cargoJobs = Math.min(jobCap, jobsWithin(RUSTC_JOB_PEAK_MEMORY_BUDGET_BYTES))
  if (cargoJobs < 1) {
    throw new Error('Engine CPU or memory budget cannot fit the requested release build jobs')
  }
  return { cargoJobs, linkJobs: Math.min(jobCap, jobsWithin(RELEASE_LINK_THREAD_MEMORY_BUDGET_BYTES)) }
}

export function sizeHeavyRustcThreads(capacity: EngineCapacity, requestedJobs: number = AUTO_SIZING): Record<string, number> {
  const { linkJobs } = sizeReleaseBuild(capacity, requestedJobs)
  const available = leaseBudget(capacity).memory_bytes - VERIFY_LANE_PROCESS_RESERVE_BYTES
  return Object.fromEntries(Object.entries(HEAVY_RUSTC_THREAD_MEMORY_BUDGET_BYTES)
    .map(([name, budget]) => [name, Math.max(1, Math.min(linkJobs, Math.floor(available / budget)))]))
}

export function sizeRustTestThreads(cargoJobs: number, concurrentShards: number = 1): number {
  const jobs = positiveSafeInteger(cargoJobs, 'Cargo jobs')
  const shards = positiveSafeInteger(concurrentShards, 'Concurrent test shards')
  const budget = Math.min(jobs, MAX_CONCURRENT_RUST_TESTS)
  if (shards > budget) throw new Error('Concurrent test shards exceed the test worker budget')
  return Math.floor(budget / shards)
}

export function sizePackageTestThreads(testJobs: number, concurrentGates: number, packageName: string): number {
  const share = sizeRustTestThreads(testJobs, concurrentGates)
  if (packageName !== HEAVIEST_TEST_PACKAGE) return share
  return share + Math.min(HEAVIEST_TEST_PACKAGE_EXTRA_THREADS, testJobs - share * concurrentGates)
}
