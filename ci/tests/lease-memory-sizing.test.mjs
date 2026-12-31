import assert from 'node:assert/strict'
import { test } from 'node:test'
import * as resourceSizing from '../src/resource-sizing.ts'
import { CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, VERIFY_LANE_NAMES } from '../src/verify-lane-names.ts'

const { sizeGate } = resourceSizing
const GIB = 1024 ** 3
const ENGINE_CAP_BYTES = 27917287424
const HOST_MEMORY_BYTES = 67320438784
const LEASE_SLOTS = 3
const LEASE_MEMORY_BYTES = Math.floor((ENGINE_CAP_BYTES - GIB) / LEASE_SLOTS)
const lab = { cpu_count: 12, memory_bytes: HOST_MEMORY_BYTES, lease_slots: LEASE_SLOTS, lease_memory_bytes: LEASE_MEMORY_BYTES }
const rustProcesses = new Map([['rust', 4]])

test('three concurrent leases on the 26 GiB engine get more than one cargo job per process', () => {
  const light = new Map([['rust', 1]])
  const sizing = sizeGate(lab, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, light)
  assert.ok(sizing.cargoJobs >= 3, `cargo jobs ${sizing.cargoJobs}`)
  assert.ok(sizing.cargoJobs * sizing.cargoConcurrency <= lab.cpu_count - 2)
  const single = sizeGate(lab, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, new Map())
  assert.equal(single.cargoJobs, 3)
  for (const [names, processes] of [[FAST_VERIFY_LANE_NAMES, 2], [VERIFY_LANE_NAMES, 5]]) {
    const heavy = sizeGate(lab, 0, 0, names, CARGO_LANE_NAMES, new Map([['rust', processes]]))
    assert.ok(heavy.cargoJobs >= 1)
    assert.ok(heavy.cargoJobs * heavy.cargoConcurrency <= lab.cpu_count - 2)
  }
})

test('each lease stays inside its share of the engine memory cap', () => {
  const sizing = sizeGate(lab, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, rustProcesses)
  const leaseBytes = sizing.cargoConcurrency * (2 * sizing.cargoJobs + 1) * GIB
  assert.ok(leaseBytes <= LEASE_MEMORY_BYTES, `lease ${leaseBytes} > ${LEASE_MEMORY_BYTES}`)
  assert.ok(LEASE_SLOTS * leaseBytes <= ENGINE_CAP_BYTES, `engine ${LEASE_SLOTS * leaseBytes} > ${ENGINE_CAP_BYTES}`)
})

test('the engine memory limit replaces the host memory the probe reports', () => {
  assert.throws(() => sizeGate({ ...lab, lease_memory_bytes: GIB }, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, rustProcesses), /budget/)
  for (const lease_memory_bytes of [0, -1, 1.5, Number.NaN, Infinity, null]) {
    assert.throws(() => sizeGate({ ...lab, lease_memory_bytes }, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, rustProcesses))
  }
})

test('package tests follow the engine CPUs, not the compile job memory rule', () => {
  assert.equal(resourceSizing.sizePackageTestJobs(lab), lab.cpu_count - 2)
  assert.ok(resourceSizing.sizePackageTestJobs(lab) > sizeGate(lab, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES).cargoJobs)
  assert.equal(resourceSizing.sizePackageTestJobs({ ...lab, cpu_count: 1 }), 1)
})

test('lint and test build share the job budget of one lease', () => {
  const wide = { ...lab, lease_memory_bytes: 12.5 * GIB }
  const sizing = sizeGate(wide, 0, 0, [...FAST_VERIFY_LANE_NAMES, 'macosClippy'], CARGO_LANE_NAMES, new Map([['rust', 1]]))
  assert.equal(sizing.cargoConcurrency, 1)
  const tokens = resourceSizing.sizeRustcTokens(wide, sizing)
  assert.equal(tokens, sizing.cargoJobs)
  assert.ok((2 * tokens + 2) * GIB <= wide.lease_memory_bytes)
  assert.equal(resourceSizing.sizeRustcTokens(wide, sizing, 3), 4)
  assert.ok((2 * 4 + 3) * GIB <= wide.lease_memory_bytes)
  assert.equal(resourceSizing.sizeRustcTokens({ ...lab, lease_memory_bytes: 10 * GIB }, sizing, 3), undefined)
  assert.equal(resourceSizing.sizeRustcTokens(wide, { ...sizing, cargoConcurrency: 2 }), undefined)
  assert.equal(resourceSizing.sizeRustcTokens(wide, { ...sizing, cargoJobs: 3 }), undefined)
  assert.equal(resourceSizing.sizeRustcTokens({ ...lab, lease_memory_bytes: 11 * GIB }, sizing), 4)
  assert.equal(resourceSizing.sizeRustcTokens({ ...lab, lease_memory_bytes: 9 * GIB }, sizing), undefined)
})

test('ciTests workers follow the CPU share of a lease, not the cargo job count', () => {
  assert.equal(typeof resourceSizing.sizeTestWorkers, 'function')
  assert.equal(resourceSizing.sizeTestWorkers(lab), 4)
  assert.equal(resourceSizing.sizeTestWorkers({ ...lab, lease_slots: 1 }), 10)
  assert.equal(resourceSizing.sizeTestWorkers({ ...lab, cpu_count: 2 }), 1)
  assert.ok(resourceSizing.sizeTestWorkers(lab) > sizeGate(lab, 0, 0, FAST_VERIFY_LANE_NAMES, CARGO_LANE_NAMES, rustProcesses).cargoJobs)
})
