import assert from 'node:assert/strict'
import { test } from 'node:test'
import { DEFAULT_VERIFY_MINUTES, MAX_OUTSIDE_VERIFY_MINUTES, MAX_VERIFY_MINUTES, STALE_ENGINE_RECOVERY, STALE_ENGINE_REFERENCE, VERIFY_TIMEOUT_MS, limitConcurrency, outsideTimeoutMs, verifyLanes, verifyTimeoutMs } from '../src/verify-lanes.ts'
import { ADMISSION_LANE_NAMES, CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, LIGHT_LANE_NAMES, RUST_LANE, VERIFY_LANE_NAMES, selectLanes } from '../src/verify-lane-names.ts'

const DEADLINE_MS = 1000
const OPTIONS = { failureDrainMs: 20, timeoutMs: DEADLINE_MS, maxConcurrent: 2 }
const stuck = () => new Promise(() => {})

test('verify-fast runs the workspace lane, the CI tests and the license audit', () => {
  assert.deepEqual([...FAST_VERIFY_LANE_NAMES], [RUST_LANE, 'ciTests', 'licenseAudit'])
  assert.deepEqual(FAST_VERIFY_LANE_NAMES.filter(name => CARGO_LANE_NAMES.has(name)), [RUST_LANE])
  assert.ok(ADMISSION_LANE_NAMES.size > 0)
  assert.ok([...ADMISSION_LANE_NAMES].every(name => LIGHT_LANE_NAMES.has(name) && !CARGO_LANE_NAMES.has(name)))
  assert.ok(!FAST_VERIFY_LANE_NAMES.includes('productionCheck'))
})

test('a failed fatal lane ends the gate although every other failure is collected', { timeout: DEADLINE_MS }, async () => {
  const started = []
  await assert.rejects(verifyLanes([
    { name: 'slow', run: stuck },
    { name: 'audit', run: async () => { throw new Error('new advisory') } },
    { name: 'queued', run: async () => { started.push('queued'); return 'unexpected' } },
  ], { ...OPTIONS, maxConcurrent: 1, reportAll: true, unboundedNames: new Set(['audit']), fatalNames: new Set(['audit']) }), error => {
    assert.match(error.message, /\[audit\] FAILED\nError: new advisory/)
    assert.match(error.message, /\[slow\] INCOMPLETE/)
    assert.match(error.message, /\[queued\] INCOMPLETE/)
    return true
  })
  assert.deepEqual(started, [])
})

test('a synchronous failure among two concurrent lanes rejects within the bounded drain, leaving a queued third lane incomplete without starting it', { timeout: DEADLINE_MS }, async () => {
  const started = []
  await assert.rejects(verifyLanes([
    { name: 'failed', run: () => { started.push('failed'); throw new Error('refusal') } },
    { name: 'running', run: stuck },
    { name: 'queued', run: async () => { started.push('queued'); return 'unexpected' } },
  ], OPTIONS), error => {
    assert.match(error.message, /\[failed\] FAILED/)
    assert.match(error.message, /\[running\] INCOMPLETE/)
    assert.match(error.message, /\[queued\] INCOMPLETE/)
    return true
  })
  assert.deepEqual(started, ['failed'])
})

test('a failed lane rejects within a bounded margin despite a hung sibling', { timeout: DEADLINE_MS }, async () => {
  const started = performance.now()
  await assert.rejects(verifyLanes([
    { name: 'hung', run: stuck },
    { name: 'ciTests', run: async () => { throw new Error('invalid source') } },
  ], OPTIONS), error => {
    assert.match(error.message, /\[ciTests\] FAILED\nError: invalid source/)
    assert.match(error.message, /\[hung\] INCOMPLETE/)
    return true
  })
  assert.ok(performance.now() - started < DEADLINE_MS / 2)
})

test('concurrent failures retain every name and command stdout/stderr', async () => {
  const names = ['rust', 'ciTests']
  await assert.rejects(verifyLanes(names.map(name => ({
    name,
    run: async () => { throw Object.assign(new Error(name), { stdout: `test ${name}`, stderr: `failure ${name}` }) },
  })), OPTIONS), error => {
    const failures = error.message.match(/\] FAILED/g)
    assert.ok(failures && failures.length > 0)
    assert.equal(failures.length, names.length)
    for (const name of names) {
      assert.ok(error.message.includes(`[${name}] FAILED`))
      assert.ok(error.message.includes(`test ${name}`))
      assert.ok(error.message.includes(`failure ${name}`))
    }
    return true
  })
})

test('report-all settles every lane, reports both failures, and respects concurrency', async () => {
  const lanes = ['firstFailure', 'firstPass', 'secondFailure', 'secondPass']
  const failureNames = lanes.filter(name => name.endsWith('Failure'))
  const passNames = lanes.filter(name => name.endsWith('Pass'))
  let active = 0
  let peak = 0
  const definitions = lanes.map(name => ({
    name,
    run: async () => {
      active += 1
      peak = Math.max(peak, active)
      await new Promise(resolve => setImmediate(resolve))
      active -= 1
      if (name.endsWith('Failure')) throw new Error(name)
      return name
    },
  }))

  await assert.rejects(verifyLanes(definitions, { ...OPTIONS, reportAll: true }), error => {
    const failures = error.message.match(/\] FAILED/g)
    assert.equal(failures?.length, 2)
    for (const name of failureNames) {
      assert.ok(error.message.includes(`[${name}] FAILED`))
    }
    for (const name of passNames) {
      assert.ok(error.message.includes(`[${name}] PASSED\n${name}`))
    }
    const settled = error.message.match(/\] (?:PASSED|FAILED)/g)
    assert.equal(settled?.length, lanes.length)
    return true
  })
  assert.equal(peak, OPTIONS.maxConcurrent)
})

test('report-all still times out and identifies unsettled lanes', { timeout: DEADLINE_MS }, async () => {
  let queuedStarted = false
  const lanes = [
    { name: 'failed', run: async () => { throw new Error('refusal') } },
    { name: 'blocked', run: stuck },
    { name: 'queued', run: async () => { queuedStarted = true; return stuck() } },
  ]
  await assert.rejects(verifyLanes(lanes, {
    timeoutMs: 30, maxConcurrent: 2, reportAll: true,
  }), error => {
    assert.match(error.message, /\[failed\] FAILED/)
    assert.match(error.message, /\[blocked\] TIMED OUT/)
    assert.match(error.message, /\[queued\] TIMED OUT/)
    assert.equal(queuedStarted, true)
    return true
  })
})

test('a wholly hung gate times out and names every unfinished lane despite the concurrency cap', { timeout: DEADLINE_MS }, async () => {
  const started = []
  await assert.rejects(verifyLanes([
    { name: 'blocked', run: stuck },
    { name: 'alsoBlocked', run: stuck },
    { name: 'queued', run: async () => { started.push('queued'); return 'unexpected' } },
  ], {
    failureDrainMs: 10, timeoutMs: 30, maxConcurrent: 2,
  }), error => {
    assert.match(error.message, /\[blocked\] TIMED OUT/)
    assert.match(error.message, /\[alsoBlocked\] TIMED OUT/)
    assert.match(error.message, /\[queued\] TIMED OUT/)
    return true
  })
  assert.deepEqual(started, [])
})

test('empty, duplicate and invalid-deadline inputs cannot pass', async () => {
  await assert.rejects(verifyLanes([], OPTIONS), /nonempty/)
  await assert.rejects(verifyLanes([
    { name: 'same', run: stuck }, { name: 'same', run: stuck },
  ], OPTIONS), /uniquely named/)
  await assert.rejects(verifyLanes([{ name: 'one', run: stuck }], { ...OPTIONS, timeoutMs: Infinity }), /deadlines/)
})

const STALE_ID = 'oi7p3wjykun5qo3au0l0jrcwe'
const STALE_REFERENCE = new Error(`! ${STALE_ID}: not found`)

test('a stale engine reference is typed once through nested verifyLanes and never retried', async () => {
  let attempts = 0
  const inner = () => verifyLanes([{
    name: 'stale',
    run: async () => { attempts += 1; throw STALE_REFERENCE },
  }], OPTIONS)
  await assert.rejects(verifyLanes([{ name: 'outer', run: inner }], OPTIONS), error => {
    assert.equal(error.message.split(STALE_ENGINE_REFERENCE).length - 1, 1)
    assert.match(error.message, new RegExp(`${STALE_ENGINE_REFERENCE}: ${STALE_ID}`))
    assert.match(error.message, new RegExp(STALE_ENGINE_RECOVERY))
    return true
  })
  assert.equal(attempts, 1)
})

test('an exec failure whose output contains a not-found id stays a normal failure', async () => {
  const execError = Object.assign(new Error('exec failed'), {
    stdout: `sh: 1: ${STALE_ID}: not found`, stderr: '',
  })
  await assert.rejects(verifyLanes([{
    name: 'red',
    run: async () => { throw execError },
  }], OPTIONS), error => {
    assert.match(error.message, /\[red\] FAILED/)
    assert.ok(!error.message.includes(`${STALE_ENGINE_REFERENCE}:`))
    assert.match(error.message, new RegExp(`${STALE_ID}: not found`))
    return true
  })
})

test('the verification budget defaults to 30 minutes and rejects minutes outside 1 to the maximum', () => {
  assert.equal(verifyTimeoutMs(DEFAULT_VERIFY_MINUTES), VERIFY_TIMEOUT_MS)
  assert.equal(DEFAULT_VERIFY_MINUTES, MAX_VERIFY_MINUTES)
  assert.equal(MAX_VERIFY_MINUTES, 30)
  assert.equal(verifyTimeoutMs(MAX_VERIFY_MINUTES), MAX_VERIFY_MINUTES * 60 * 1000)
  for (const minutes of [0, -2, 1.5, Number.NaN, MAX_VERIFY_MINUTES + 1]) {
    assert.throws(() => verifyTimeoutMs(minutes), /positive safe integer/)
  }
})

test('only the outside checks may take up to 90 minutes', () => {
  assert.equal(MAX_OUTSIDE_VERIFY_MINUTES, 90)
  assert.equal(outsideTimeoutMs(MAX_OUTSIDE_VERIFY_MINUTES), 90 * 60 * 1000)
  for (const minutes of [0, -2, 1.5, Number.NaN, MAX_OUTSIDE_VERIFY_MINUTES + 1]) {
    assert.throws(() => outsideTimeoutMs(minutes), /positive safe integer/)
  }
})

test('lane filter selects a subset in inventory order and rejects unknown or repeated names', () => {
  assert.deepEqual(selectLanes(VERIFY_LANE_NAMES, ''), VERIFY_LANE_NAMES)
  assert.deepEqual(selectLanes(VERIFY_LANE_NAMES, 'muslClippy,rust'), ['rust', 'muslClippy'])
  assert.throws(() => selectLanes(VERIFY_LANE_NAMES, 'nope'))
  assert.throws(() => selectLanes(VERIFY_LANE_NAMES, 'rust,rust'))
  assert.throws(() => selectLanes(FAST_VERIFY_LANE_NAMES, 'muslClippy'))
})

test('limitConcurrency never exceeds its limit and releases the slot of a failed run', async () => {
  const limited = limitConcurrency(2)
  let active = 0
  let peak = 0
  const runs = Array.from({ length: 6 }, (_, index) => limited(async () => {
    active += 1
    peak = Math.max(peak, active)
    await new Promise(resolve => setImmediate(resolve))
    active -= 1
    if (index === 0) throw new Error('failed run')
    return index
  }))
  const settled = await Promise.allSettled(runs)
  assert.equal(peak, 2)
  assert.deepEqual(settled.map(({ status }) => status), ['rejected', ...Array(5).fill('fulfilled')])
})
