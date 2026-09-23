import assert from 'node:assert/strict'
import { test } from 'node:test'
import { sizeGate } from '../src/resource-sizing.ts'

const GIB = 1024 ** 3

test('engine CPU and memory jointly bound automatic gate sizing', () => {
  const cases = [
    { cpu_count: 16, memory_bytes: 32 * GIB, expected: { cargoJobs: 2, laneConcurrency: 6 } },
    { cpu_count: 8, memory_bytes: 16 * GIB, expected: { cargoJobs: 2, laneConcurrency: 3 } },
    { cpu_count: 4, memory_bytes: 8 * GIB, expected: { cargoJobs: 3, laneConcurrency: 1 } },
    { cpu_count: 1, memory_bytes: 2 * GIB, expected: { cargoJobs: 1, laneConcurrency: 1 } },
  ]
  let checked = 0
  for (const { cpu_count, memory_bytes, expected } of cases) {
    assert.deepEqual(sizeGate({ cpu_count, memory_bytes }), expected)
    checked += 1
  }
  assert.ok(checked > 0)
  assert.equal(checked, cases.length)
})

test('shared-engine overrides can reduce either or both dimensions', () => {
  const capacity = { cpu_count: 16, memory_bytes: 32 * GIB }
  assert.deepEqual(sizeGate(capacity, 1), { cargoJobs: 1, laneConcurrency: 10 })
  assert.deepEqual(sizeGate(capacity, 0, 2), { cargoJobs: 7, laneConcurrency: 2 })
  assert.deepEqual(sizeGate(capacity, 1, 1), { cargoJobs: 1, laneConcurrency: 1 })
})

test('invalid probe and override values fail closed', () => {
  const capacity = { cpu_count: 8, memory_bytes: 16 * GIB }
  const invalid = [
    [{ cpu_count: 0, memory_bytes: 16 * GIB }, 0, 0],
    [{ cpu_count: 8, memory_bytes: 0 }, 0, 0],
    [{ cpu_count: 1.5, memory_bytes: 16 * GIB }, 0, 0],
    [capacity, -1, 0],
    [capacity, 0, 1.5],
  ]
  let rejected = 0
  for (const [probe, jobs, lanes] of invalid) {
    assert.throws(() => sizeGate(probe, jobs, lanes))
    rejected += 1
  }
  assert.ok(rejected > 0)
  assert.equal(rejected, invalid.length)
})
