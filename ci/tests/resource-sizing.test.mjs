import assert from 'node:assert/strict'
import { test } from 'node:test'
import { sizeGate, sizeOptimizedTestJobs, sizeReleaseBuild, sizeRustTestThreads } from '../src/resource-sizing.ts'
import { CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, VERIFY_LANE_NAMES } from '../src/verify-lane-names.ts'

const GIB = 1024 ** 3
test('Rust test workers share a bounded lane budget across active shards', () => {
  const cases = [[1, 1, 1], [2, 2, 1], [7, 2, 3], [198, 1, 8], [198, 2, 4]]
  let checked = 0
  for (const [jobs, shards, expected] of cases) {
    const actual = sizeRustTestThreads(jobs, shards)
    assert.equal(actual, expected)
    assert.ok(actual > 0)
    assert.ok(actual * shards <= Math.min(jobs, 8))
    checked += 1
  }
  assert.ok(checked > 0)
  assert.equal(checked, cases.length)
  assert.equal(sizeRustTestThreads(198), 8)
})

test('Rust test worker sizing refuses invalid and over-budget shard allocations', () => {
  const cases = [[0, 1], [-1, 1], [1.5, 1], [Number.NaN, 1], [Infinity, 1],
    [8, 0], [8, -1], [8, 1.5], [8, Number.NaN], [8, Infinity], [1, 2], [198, 9]]
  let rejected = 0
  for (const [jobs, shards] of cases) {
    assert.throws(() => sizeRustTestThreads(jobs, shards))
    rejected += 1
  }
  assert.ok(rejected > 0)
  assert.equal(rejected, cases.length)
})

test('engine sizing maximises concurrent cargo jobs within fixed shared headroom', () => {
  const cases = [
    { capacity: { cpu_count: 16, memory_bytes: 32 * GIB },
      lanes: 11, expected: { cargoJobs: 7, laneConcurrency: 2 } },
    { capacity: { cpu_count: 16, memory_bytes: 32 * GIB },
      lanes: 1, expected: { cargoJobs: 14, laneConcurrency: 1 } },
    { capacity: { cpu_count: 64, memory_bytes: 128 * GIB },
      lanes: 11, expected: { cargoJobs: 31, laneConcurrency: 2 } },
    { capacity: { cpu_count: 8, memory_bytes: 16 * GIB },
      lanes: 11, expected: { cargoJobs: 3, laneConcurrency: 2 } },
    { capacity: { cpu_count: 12, memory_bytes: 67320438784 },
      lanes: 11, expected: { cargoJobs: 5, laneConcurrency: 2 } },
    { capacity: { cpu_count: 4, memory_bytes: 6 * GIB },
      lanes: 11, expected: { cargoJobs: 1, laneConcurrency: 2 } },
    { capacity: { cpu_count: 64, memory_bytes: 8 * GIB },
      lanes: 11, expected: { cargoJobs: 6, laneConcurrency: 1 } },
    { capacity: { cpu_count: 10, memory_bytes: 12528381952 },
      lanes: 11, expected: { cargoJobs: 4, laneConcurrency: 2 } },
  ]
  let checked = 0
  for (const { capacity, lanes, expected } of cases) {
    assert.deepEqual(sizeGate(capacity, 0, 0, VERIFY_LANE_NAMES.slice(0, lanes), CARGO_LANE_NAMES), expected)
    checked += 1
  }
  assert.ok(checked > 0)
  assert.equal(checked, cases.length)
})

test('production eight lanes count the shared Rust target once', () => {
  assert.equal(VERIFY_LANE_NAMES.length, 8)
  assert.deepEqual(sizeGate({ cpu_count: 32, memory_bytes: 128 * GIB }, 0, 0, VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 10, laneConcurrency: 7 })
})

test('warm gate capacity fits eight Rust jobs in two lanes', () => {
  const capacity = { cpu_count: 10, memory_bytes: 12528381952 }
  assert.deepEqual(sizeGate(capacity, 0, 0, VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 4, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 8, 1, VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 8, laneConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 5, 2, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), /budget/)
  assert.deepEqual(sizeGate(capacity, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 8, laneConcurrency: 1 })
})

test('two-lane override fits the measured eight-GiB machine and clamps for verify-fast', () => {
  const capacity = { cpu_count: 8, memory_bytes: 8 * GIB }
  assert.deepEqual(sizeGate(capacity, 0, 2, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 2, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 0, 2, VERIFY_LANE_NAMES.slice(0, 1), CARGO_LANE_NAMES), { cargoJobs: 6, laneConcurrency: 1 })
  assert.deepEqual(sizeGate(capacity, 0, 2, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 2, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 0, 1, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 6, laneConcurrency: 1 })
})

test('positive overrides are bounded by available CPU memory and lane count', () => {
  const capacity = { cpu_count: 16, memory_bytes: 32 * GIB }
  assert.deepEqual(sizeGate(capacity, 1, 0, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: VERIFY_LANE_NAMES.length })
  assert.deepEqual(sizeGate(capacity, 0, 2, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 7, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 1, 1, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 8, 2, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), /budget/)
  assert.throws(() => sizeGate({ cpu_count: 16, memory_bytes: 16 * GIB }, 0, VERIFY_LANE_NAMES.length + 1, VERIFY_LANE_NAMES, CARGO_LANE_NAMES), /budget/)
  assert.deepEqual(sizeGate({ cpu_count: 16, memory_bytes: 24 * GIB }, 0, VERIFY_LANE_NAMES.length + 1, VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 1, laneConcurrency: VERIFY_LANE_NAMES.length })
  assert.deepEqual(sizeGate({ cpu_count: 16, memory_bytes: 40 * GIB }, 0, VERIFY_LANE_NAMES.length + 1, VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 3, laneConcurrency: VERIFY_LANE_NAMES.length })
})

test('invalid probes and negative overrides fail closed', () => {
  const capacity = { cpu_count: 8, memory_bytes: 16 * GIB }
  const invalid = [
    [{ ...capacity, cpu_count: 0 }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [{ ...capacity, memory_bytes: 0 }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [{ ...capacity, memory_bytes: 2 * GIB }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, -1, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, 0, -1, ['rust'], CARGO_LANE_NAMES],
    [capacity, 1.5, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, 0, 0, [], CARGO_LANE_NAMES],
    [capacity, 0, 0, ['youtrackTests'], CARGO_LANE_NAMES],
    [capacity, 0, 0, ['rust', 'rust'], CARGO_LANE_NAMES],
  ]
  let rejected = 0
  for (const args of invalid) {
    assert.throws(() => sizeGate(...args))
    rejected += 1
  }
  assert.ok(rejected > 0)
  assert.equal(rejected, invalid.length)
})

test('release LTO sizing fits fat-LTO link memory and fails closed', () => {
  const measured = { cpu_count: 10, memory_bytes: 12528381952 }
  const cases = [
    { capacity: measured },
    { capacity: { cpu_count: 4, memory_bytes: 8 * GIB } },
    { capacity: { cpu_count: 64, memory_bytes: 128 * GIB } },
    { capacity: { cpu_count: 2, memory_bytes: 128 * GIB } },
  ]
  const expectedJobs = [2, 1, 31, 1]
  assert.ok(expectedJobs.length >= 3)
  const results = cases.map(({ capacity }) => sizeReleaseBuild(capacity))
  assert.equal(results.length, expectedJobs.length)
  assert.deepEqual(results, expectedJobs)
  assert.ok(results.every(Number.isSafeInteger))
  assert.ok(sizeReleaseBuild(measured) < sizeGate(measured).cargoJobs)
})

test('release LTO sizing rejects impossible capacity', () => {
  const measured = { cpu_count: 10, memory_bytes: 12528381952 }
  const invalid = [
    { cpu_count: 8, memory_bytes: 4 * GIB },
    { cpu_count: 8, memory_bytes: 5 * GIB },
    { ...measured, cpu_count: 0 },
    { ...measured, memory_bytes: 0 },
  ]
  let rejected = 0
  for (const capacity of invalid) {
    assert.throws(() => sizeReleaseBuild(capacity))
    rejected += 1
  }
  assert.ok(rejected > 0)
  assert.equal(rejected, invalid.length)
})

test('optimized tests retain one job on a single-job gate and halve larger gates', () => {
  const gateJobs = [1, 2, 3, 4, 7, 14, 31]
  const expectedJobs = [1, 1, 1, 2, 3, 7, 15]
  const capacity = { cpu_count: 64, memory_bytes: 128 * GIB }
  assert.ok(expectedJobs.length >= 3)
  const results = gateJobs.map(jobs => sizeOptimizedTestJobs(jobs, capacity))
  assert.equal(results.length, expectedJobs.length)
  assert.deepEqual(results, expectedJobs)
  const invalid = [0, -1, 1.5, Number.NaN]
  assert.ok(invalid.length >= 3)
  let rejected = 0
  for (const jobs of invalid) {
    assert.throws(() => sizeOptimizedTestJobs(jobs, capacity))
    rejected += 1
  }
  assert.equal(rejected, invalid.length)
  const measured = { cpu_count: 10, memory_bytes: 12528381952 }
  assert.ok(sizeOptimizedTestJobs(sizeGate(measured).cargoJobs, measured) < sizeGate(measured).cargoJobs)
})

test('small engines and a one-job override keep the musl test lane serial', () => {
  const capacities = [
    { capacity: { cpu_count: 4, memory_bytes: 6 * GIB } },
    { capacity: { cpu_count: 3, memory_bytes: 8 * GIB } },
    { capacity: { cpu_count: 16, memory_bytes: 32 * GIB }, cargoJobsOverride: 1 },
  ]
  assert.ok(capacities.length >= 3)
  const jobs = capacities.map(({ capacity, cargoJobsOverride = 0 }) => {
    const gateJobs = sizeGate(capacity, cargoJobsOverride).cargoJobs
    return sizeOptimizedTestJobs(gateJobs, capacity)
  })
  assert.deepEqual(jobs, [1, 1, 1])
  assert.throws(() => sizeOptimizedTestJobs(1, { cpu_count: 8, memory_bytes: 3 * GIB }), /budget/)
})

test('a concurrent package test build halves the Rust lane compile share', () => {
  const capacity = { cpu_count: 16, memory_bytes: 64 * GIB }
  const lanes = FAST_VERIFY_LANE_NAMES.slice(0, 1)
  const alone = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES)
  const shared = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES, new Map([['rust', 1]]))
  assert.ok(alone.cargoJobs > 0)
  assert.ok(shared.cargoJobs > 0)
  assert.equal(shared.cargoJobs, alone.cargoJobs / 2)
  assert.ok(shared.cargoJobs * 2 <= capacity.cpu_count - 2)
})
