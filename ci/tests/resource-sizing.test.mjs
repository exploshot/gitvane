import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { sizeHeavyRustcThreads, sizeGate, sizePackageTestThreads, sizeReleaseBuild, sizeRustTestThreads } from '../src/resource-sizing.ts'
import { CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, VERIFY_LANE_NAMES, selectLanes } from '../src/verify-lane-names.ts'

const GIB = 1024 ** 3
const EIGHT_LANES = ['rust', 'muslDaemonTests', 'muslClippy', 'gitCredentialAttributes', 'plainOne', 'plainTwo', 'ciTests', 'macosClippy']
test('one and four broker slots divide gate and release budgets and reject invalid capacity', () => {
  const capacity = { lease_slots: 1, cpu_count: 12, memory_bytes: 32 * GIB }
  assert.equal(sizeGate(capacity).cargoJobs, 10)
  // CPU is no longer divided by the slots: memory (2 GiB per rustc job, 1 GiB per process) is the per-lease budget.
  assert.equal(sizeGate({ ...capacity, lease_slots: 4 }).cargoJobs, 3)
  assert.throws(() => sizeGate({ cpu_count: capacity.cpu_count, memory_bytes: capacity.memory_bytes }))
  assert.throws(() => sizeGate({ ...capacity, lease_slots: 4 }, 7), /budget/)
  assert.equal(sizeGate({ ...capacity, cpu_count: 2, lease_slots: 4 }).cargoJobs, 1)
  assert.equal(sizeReleaseBuild(capacity).cargoJobs, 10)
  assert.deepEqual(sizeReleaseBuild(capacity, 2), { cargoJobs: 2, linkJobs: 2 })
  assert.equal(sizeReleaseBuild({ ...capacity, lease_slots: 4 }, 8).cargoJobs, 3)
  assert.equal(sizeReleaseBuild({ ...capacity, lease_slots: 4 }).cargoJobs, 3)
  assert.equal(sizeReleaseBuild({ ...capacity, cpu_count: 2, lease_slots: 4 }).cargoJobs, 1)
  assert.throws(() => sizeReleaseBuild({ ...capacity, memory_bytes: 4 * GIB, lease_slots: 4 }), /budget/)
  for (const lease_slots of [0, -1, 1.5, Number.NaN, Infinity, null]) {
    assert.throws(() => sizeGate({ ...capacity, lease_slots }))
    assert.throws(() => sizeReleaseBuild({ ...capacity, lease_slots }))
  }
})

test('every group of the pull request checks fits a hosted runner', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/pr-checks.yml', import.meta.url), 'utf8')
  const groups = [...workflow.matchAll(/^ +lanes: (\S+)$/gm)].map(match => match[1])
  assert.ok(groups.length >= 3)
  for (const group of groups) {
    const lanes = selectLanes(VERIFY_LANE_NAMES, group)
    assert.ok(lanes.length > 0)
    assert.equal(sizeGate({ lease_slots: 1, cpu_count: 4, memory_bytes: 15 * GIB }, 2, 0, lanes, CARGO_LANE_NAMES, new Map([['rust', 1]])).cargoJobs, 2, group)
  }
})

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

test('the package with the most test work gets one more thread while CPUs are free', () => {
  const cases = [[10, 4, 3], [9, 4, 3], [8, 4, 2], [2, 2, 1], [198, 4, 3], [10, 1, 9]]
  let checked = 0
  for (const [jobs, gates, expected] of cases) {
    const heaviest = sizePackageTestThreads(jobs, gates, 'git-engine')
    const other = sizePackageTestThreads(jobs, gates, 'gitvane-cli')
    assert.equal(heaviest, expected)
    assert.equal(other, sizeRustTestThreads(jobs, gates))
    assert.ok(heaviest + other * (gates - 1) <= jobs)
    checked += 1
  }
  assert.equal(checked, cases.length)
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
    { capacity: { lease_slots: 1, cpu_count: 16, memory_bytes: 32 * GIB },
      lanes: 11, expected: { cargoJobs: 7, laneConcurrency: 2, cargoConcurrency: 2 } },
    { capacity: { lease_slots: 1, cpu_count: 16, memory_bytes: 32 * GIB },
      lanes: 1, expected: { cargoJobs: 14, laneConcurrency: 1, cargoConcurrency: 1 } },
    { capacity: { lease_slots: 1, cpu_count: 64, memory_bytes: 128 * GIB },
      lanes: 11, expected: { cargoJobs: 31, laneConcurrency: 2, cargoConcurrency: 2 } },
    { capacity: { lease_slots: 1, cpu_count: 8, memory_bytes: 16 * GIB },
      lanes: 11, expected: { cargoJobs: 3, laneConcurrency: 2, cargoConcurrency: 2 } },
    { capacity: { lease_slots: 1, cpu_count: 12, memory_bytes: 67320438784 },
      lanes: 11, expected: { cargoJobs: 5, laneConcurrency: 2, cargoConcurrency: 2 } },
    { capacity: { lease_slots: 1, cpu_count: 4, memory_bytes: 6 * GIB },
      lanes: 11, expected: { cargoJobs: 2, laneConcurrency: 1, cargoConcurrency: 1 } },
    { capacity: { lease_slots: 1, cpu_count: 64, memory_bytes: 8 * GIB },
      lanes: 11, expected: { cargoJobs: 3, laneConcurrency: 1, cargoConcurrency: 1 } },
    { capacity: { lease_slots: 1, cpu_count: 10, memory_bytes: 12528381952 },
      lanes: 11, expected: { cargoJobs: 4, laneConcurrency: 1, cargoConcurrency: 1 } },
  ]
  let checked = 0
  for (const { capacity, lanes, expected } of cases) {
    assert.deepEqual(sizeGate(capacity, 0, 0, EIGHT_LANES.slice(0, lanes), CARGO_LANE_NAMES), expected)
    checked += 1
  }
  assert.ok(checked > 0)
  assert.equal(checked, cases.length)
})

test('eight lanes count the shared Rust target once', () => {
  assert.equal(EIGHT_LANES.length, 8)
  assert.deepEqual(sizeGate({ lease_slots: 1, cpu_count: 32, memory_bytes: 128 * GIB }, 0, 0, EIGHT_LANES, CARGO_LANE_NAMES),
    { cargoJobs: 10, laneConcurrency: 6, cargoConcurrency: 3 })
})

test('warm gate capacity fits four 2 GiB Rust jobs in one lane', () => {
  const capacity = { lease_slots: 1, cpu_count: 10, memory_bytes: 12528381952 }
  assert.deepEqual(sizeGate(capacity, 0, 0, EIGHT_LANES, CARGO_LANE_NAMES),
    { cargoJobs: 4, laneConcurrency: 1, cargoConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 8, 1, EIGHT_LANES, CARGO_LANE_NAMES), /budget/)
  assert.deepEqual(sizeGate(capacity, 4, 1, EIGHT_LANES, CARGO_LANE_NAMES),
    { cargoJobs: 4, laneConcurrency: 1, cargoConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 5, 2, EIGHT_LANES, CARGO_LANE_NAMES), /budget/)
  assert.deepEqual(sizeGate(capacity, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES),
    { cargoJobs: 4, laneConcurrency: 1, cargoConcurrency: 1 })
})

test('two-lane override fits the measured eight-GiB machine and clamps for verify-fast', () => {
  const capacity = { lease_slots: 1, cpu_count: 8, memory_bytes: 8 * GIB }
  assert.deepEqual(sizeGate(capacity, 0, 2, EIGHT_LANES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: 2, cargoConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 0, 2, EIGHT_LANES.slice(0, 1), CARGO_LANE_NAMES), { cargoJobs: 3, laneConcurrency: 1, cargoConcurrency: 1 })
  assert.deepEqual(sizeGate(capacity, 0, 2, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: 2, cargoConcurrency: 1 })
  assert.deepEqual(sizeGate(capacity, 0, 1, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES), { cargoJobs: 3, laneConcurrency: 1, cargoConcurrency: 1 })
})

test('positive overrides are bounded by available CPU memory and lane count', () => {
  const capacity = { lease_slots: 1, cpu_count: 16, memory_bytes: 32 * GIB }
  assert.deepEqual(sizeGate(capacity, 1, 0, EIGHT_LANES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: EIGHT_LANES.length, cargoConcurrency: 4 })
  assert.deepEqual(sizeGate(capacity, 0, 2, EIGHT_LANES, CARGO_LANE_NAMES), { cargoJobs: 7, laneConcurrency: 2, cargoConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 1, 1, EIGHT_LANES, CARGO_LANE_NAMES), { cargoJobs: 1, laneConcurrency: 1, cargoConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 8, 2, EIGHT_LANES, CARGO_LANE_NAMES), /budget/)
  assert.throws(() => sizeGate({ lease_slots: 1, cpu_count: 16, memory_bytes: 16 * GIB }, 0, EIGHT_LANES.length + 1, EIGHT_LANES, CARGO_LANE_NAMES), /budget/)
  assert.throws(() => sizeGate({ lease_slots: 1, cpu_count: 16, memory_bytes: 24 * GIB }, 0, EIGHT_LANES.length + 1, EIGHT_LANES, CARGO_LANE_NAMES), /budget/)
  assert.deepEqual(sizeGate({ lease_slots: 1, cpu_count: 16, memory_bytes: 40 * GIB }, 0, EIGHT_LANES.length + 1, EIGHT_LANES, CARGO_LANE_NAMES),
    { cargoJobs: 1, laneConcurrency: EIGHT_LANES.length, cargoConcurrency: 4 })
})

test('invalid probes and negative overrides fail closed', () => {
  const capacity = { lease_slots: 1, cpu_count: 8, memory_bytes: 16 * GIB }
  const invalid = [
    [{ ...capacity, cpu_count: 0 }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [{ ...capacity, memory_bytes: 0 }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [{ ...capacity, memory_bytes: 2 * GIB }, 0, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, -1, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, 0, -1, ['rust'], CARGO_LANE_NAMES],
    [capacity, 1.5, 0, ['rust'], CARGO_LANE_NAMES],
    [capacity, 0, 0, [], CARGO_LANE_NAMES],
    [capacity, 0, 0, ['ciTests'], CARGO_LANE_NAMES],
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

test('release sizing gives a compile job 2 GiB and a link thread 1 GiB', () => {
  const measured = { lease_slots: 1, cpu_count: 10, memory_bytes: 12528381952 }
  const cases = [
    { capacity: measured },
    { capacity: { lease_slots: 1, cpu_count: 4, memory_bytes: 8 * GIB } },
    { capacity: { lease_slots: 1, cpu_count: 64, memory_bytes: 128 * GIB } },
    { capacity: { lease_slots: 1, cpu_count: 2, memory_bytes: 128 * GIB } },
  ]
  const expectedJobs = [[4, 8], [2, 2], [62, 62], [1, 1]].map(([cargoJobs, linkJobs]) => ({ cargoJobs, linkJobs }))
  assert.ok(expectedJobs.length >= 3)
  const results = cases.map(({ capacity }) => sizeReleaseBuild(capacity))
  assert.equal(results.length, expectedJobs.length)
  assert.deepEqual(results, expectedJobs)
  assert.ok(results.flatMap(Object.values).every(Number.isSafeInteger))
})

test('release sizing rejects impossible capacity', () => {
  const measured = { lease_slots: 1, cpu_count: 10, memory_bytes: 12528381952 }
  const invalid = [
    { lease_slots: 1, cpu_count: 8, memory_bytes: 2 * GIB },
    { lease_slots: 1, cpu_count: 8, memory_bytes: 3 * GIB },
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

test('a concurrent package test build halves the Rust lane compile share', () => {
  const capacity = { lease_slots: 1, cpu_count: 16, memory_bytes: 64 * GIB }
  const lanes = FAST_VERIFY_LANE_NAMES.slice(0, 1)
  const alone = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES)
  const shared = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES, new Map([['rust', 1]]))
  assert.ok(alone.cargoJobs > 0)
  assert.ok(shared.cargoJobs > 0)
  assert.equal(shared.cargoJobs, alone.cargoJobs / 2)
  assert.ok(shared.cargoJobs * 2 <= capacity.cpu_count - 2)
})

for (const [name, capacity, concurrency, jobs] of [
  ['lab', { cpu_count: 12, memory_bytes: 26 * GIB, lease_slots: 3 }, 1, 3],
  ['local', { cpu_count: 16, memory_bytes: 64 * GIB, lease_slots: 1 }, 2, 7],
  ['large', { cpu_count: 64, memory_bytes: 128 * GIB, lease_slots: 3 }, 2, 10],
]) {
  test(`${name} bounds six production Cargo processes by the lease memory`, () => {
    const processes = 6
    const sizing = sizeGate(capacity, 0, 1, ['rust'], CARGO_LANE_NAMES,
      new Map([['rust', processes - 1]]))
    const cpuBudget = capacity.cpu_count - 2
    const memoryBudget = Math.floor((capacity.memory_bytes - GIB) / capacity.lease_slots)
    assert.equal(sizing.cargoConcurrency, concurrency)
    assert.equal(sizing.cargoJobs, jobs)
    assert.ok(sizing.cargoConcurrency * sizing.cargoJobs <= cpuBudget)
    assert.ok(sizing.cargoConcurrency * (2 * sizing.cargoJobs + 1) * GIB <= memoryBudget)
    assert.ok(sizeReleaseBuild(capacity).cargoJobs * 2 * GIB + GIB <= memoryBudget)
    assert.doesNotThrow(() => sizeGate(capacity, 0, 0, VERIFY_LANE_NAMES, CARGO_LANE_NAMES,
      new Map([['rust', processes - 1]])))
    assert.equal(sizeGate({ ...capacity, cpu_count: 2, lease_slots: 3 }, 0, 1,
      ['rust'], CARGO_LANE_NAMES, new Map([['rust', processes - 1]])).cargoJobs, 1)
    assert.throws(() => sizeGate({ ...capacity, memory_bytes: GIB + capacity.lease_slots * GIB - 1 },
      0, 1, ['rust'], CARGO_LANE_NAMES, new Map([['rust', processes - 1]])), /budget/)
  })
}

test('the 12-CPU 26 GiB engine with three slots keeps at least three cargo jobs per process and stays inside the engine cap', () => {
  const ENGINE_CAP = 26 * GIB
  const lease = Math.floor((ENGINE_CAP - GIB) / 3)
  for (const memory_bytes of [ENGINE_CAP, Math.floor(62.7 * GIB)]) {
    const capacity = { cpu_count: 12, memory_bytes, lease_slots: 3, lease_memory_bytes: lease }
    // verify-fast with package tests, verify-fast without, and the full verify of the CI rust shard
    for (const [lanes, extra] of [[FAST_VERIFY_LANE_NAMES, 2], [FAST_VERIFY_LANE_NAMES, 1], [VERIFY_LANE_NAMES, 1]]) {
      const sizing = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES, new Map([['rust', extra]]))
      assert.ok(sizing.cargoJobs >= 3, `jobs ${sizing.cargoJobs}`)
      const leaseBytes = sizing.cargoConcurrency * (2 * sizing.cargoJobs + 1) * GIB
      assert.ok(3 * leaseBytes <= ENGINE_CAP, `three leases ${3 * leaseBytes} > ${ENGINE_CAP}`)
    }
  }
})

test('every rustc job is budgeted at 2 GiB so a measured 2.15 GiB peak does not exceed the lease', () => {
  const capacity = { cpu_count: 16, memory_bytes: 32 * GIB, lease_slots: 3 }
  const lease = Math.floor((32 * GIB - GIB) / 3)
  for (const lanes of [FAST_VERIFY_LANE_NAMES, VERIFY_LANE_NAMES]) {
    const sizing = sizeGate(capacity, 0, 0, lanes, CARGO_LANE_NAMES, new Map([['rust', 1]]))
    assert.ok(sizing.cargoConcurrency * (sizing.cargoJobs * 2.15 + 1) * GIB <= lease)
  }
})

test('each heavy crate gets as many release threads as its own budget fits', () => {
  const engine = (gib) => ({ cpu_count: 12, memory_bytes: 64 * 1024 ** 3, lease_slots: 1, lease_memory_bytes: gib * 1024 ** 3 })
  const expected = [[10.671875, 1, 3, 7], [12.5, 2, 4, 9], [26, 5, 9, 10], [4, 1, 1, 2]]
  assert.deepEqual(expected.map(([gib]) => sizeHeavyRustcThreads(engine(gib))), expected.map(([, library, program, other]) =>
    ({ 'gitvane-gpui': library, 'gitvane-gpui/bin': program, 'gitvane-cli': other, 'gitvane-daemon': other })))
  assert.deepEqual(Object.values(sizeHeavyRustcThreads(engine(26), 2)), [2, 2, 2, 2])
})
