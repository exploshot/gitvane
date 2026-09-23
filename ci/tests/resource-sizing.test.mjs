import assert from 'node:assert/strict'
import { test } from 'node:test'
import { sizeGate } from '../src/resource-sizing.ts'

const GIB = 1024 ** 3
const VERIFIED = true
const UNVERIFIED = false

test('verified engine sizing accounts for runnable Rust lanes and shared headroom', () => {
  const cases = [
    { capacity: { cpu_count: 16, memory_bytes: 32 * GIB, engine_capacity_verified: VERIFIED },
      lanes: 12, rustLanes: 3, expected: { cargoJobs: 2, laneConcurrency: 4 } },
    { capacity: { cpu_count: 16, memory_bytes: 32 * GIB, engine_capacity_verified: VERIFIED },
      lanes: 1, rustLanes: 1, expected: { cargoJobs: 7, laneConcurrency: 1 } },
    { capacity: { cpu_count: 64, memory_bytes: 128 * GIB, engine_capacity_verified: VERIFIED },
      lanes: 12, rustLanes: 3, expected: { cargoJobs: 10, laneConcurrency: 4 } },
    { capacity: { cpu_count: 8, memory_bytes: 16 * GIB, engine_capacity_verified: VERIFIED },
      lanes: 12, rustLanes: 3, expected: { cargoJobs: 1, laneConcurrency: 2 } },
    { capacity: { cpu_count: 64, memory_bytes: 8 * GIB, engine_capacity_verified: VERIFIED },
      lanes: 12, rustLanes: 3, expected: { cargoJobs: 1, laneConcurrency: 1 } },
  ]
  let checked = 0
  for (const { capacity, lanes, rustLanes, expected } of cases) {
    assert.deepEqual(sizeGate(capacity, -1, -1, lanes, rustLanes), expected)
    checked += 1
  }
  assert.ok(checked > 0)
  assert.equal(checked, cases.length)
})

test('unverified parent engine limits force conservative automatic sizing', () => {
  const capacity = { cpu_count: 64, memory_bytes: 128 * GIB, engine_capacity_verified: UNVERIFIED }
  assert.deepEqual(sizeGate(capacity, -1, -1, 12, 3), { cargoJobs: 1, laneConcurrency: 1 })
  assert.deepEqual(sizeGate(capacity, 2, 2, 12, 3), { cargoJobs: 2, laneConcurrency: 2 })
})

test('positive overrides are bounded by available CPU memory and lane count', () => {
  const capacity = { cpu_count: 16, memory_bytes: 32 * GIB, engine_capacity_verified: VERIFIED }
  assert.deepEqual(sizeGate(capacity, 1, -1, 12, 3), { cargoJobs: 1, laneConcurrency: 10 })
  assert.deepEqual(sizeGate(capacity, -1, 2, 12, 3), { cargoJobs: 3, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 1, 1, 12, 3), { cargoJobs: 1, laneConcurrency: 1 })
  assert.throws(() => sizeGate(capacity, 8, 2, 12, 3), /budget/)
  assert.throws(() => sizeGate(capacity, -1, 13, 12, 3), /lane count/)
})

test('invalid probes and explicit zero overrides fail closed', () => {
  const capacity = { cpu_count: 8, memory_bytes: 16 * GIB, engine_capacity_verified: VERIFIED }
  const invalid = [
    [{ ...capacity, cpu_count: 0 }, -1, -1, 1, 1],
    [{ ...capacity, memory_bytes: 0 }, -1, -1, 1, 1],
    [{ ...capacity, engine_capacity_verified: undefined }, -1, -1, 1, 1],
    [capacity, 0, -1, 1, 1],
    [capacity, -1, 0, 1, 1],
    [capacity, 1.5, -1, 1, 1],
    [capacity, -1, -1, 0, 1],
    [capacity, -1, -1, 1, 2],
  ]
  let rejected = 0
  for (const args of invalid) {
    assert.throws(() => sizeGate(...args))
    rejected += 1
  }
  assert.ok(rejected > 0)
  assert.equal(rejected, invalid.length)
})
