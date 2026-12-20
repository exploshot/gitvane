import assert from 'node:assert/strict'
import { test } from 'node:test'
import { DEFAULT_VERIFY_MINUTES, MAX_VERIFY_MINUTES, STALE_ENGINE_RECOVERY, STALE_ENGINE_REFERENCE, VERIFY_TIMEOUT_MS, verifyLanes, verifyTimeoutMs } from '../src/verify-lanes.ts'
import { CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, RUST_LANE, VERIFY_LANE_NAMES, selectLanes, touchesHookSources } from '../src/verify-lane-names.ts'

const DEADLINE_MS = 1000
const OPTIONS = { failureDrainMs: 20, timeoutMs: DEADLINE_MS, maxConcurrent: 2 }
const stuck = () => new Promise(() => {})

test('the production lane list starts Cargo work before other lanes', () => {
  assert.ok(VERIFY_LANE_NAMES.length > 0)
  assert.equal(VERIFY_LANE_NAMES.length, 8)
  assert.equal(CARGO_LANE_NAMES.size, 6)
  assert.deepEqual([...CARGO_LANE_NAMES], ['rust', 'muslClippy', 'muslDaemonTests', 'macosClippy', 'gitCredentialAttributes', 'licenseAudit'])
  assert.equal(VERIFY_LANE_NAMES[0], RUST_LANE)
  assert.ok(VERIFY_LANE_NAMES.includes(RUST_LANE))
  assert.equal(VERIFY_LANE_NAMES[1], 'muslDaemonTests')
  assert.equal(VERIFY_LANE_NAMES[2], 'muslClippy')
  assert.equal(VERIFY_LANE_NAMES[3], 'gitCredentialAttributes')
})

test('verify-fast pairs the workspace lane, which carries the production check, with the CI tests', () => {
  assert.equal(FAST_VERIFY_LANE_NAMES.length, 2)
  assert.deepEqual([...FAST_VERIFY_LANE_NAMES], [RUST_LANE, 'ciTests'])
  assert.ok(FAST_VERIFY_LANE_NAMES.filter(name => name !== 'ciTests').every(name => CARGO_LANE_NAMES.has(name)))
  assert.ok(!FAST_VERIFY_LANE_NAMES.includes('productionCheck'))
})

test('explicit scheduling caps at two concurrent lanes and fills released slots', async () => {
  const started = []
  const releases = new Map()
  const names = ['first', 'second', 'third']
  const report = verifyLanes(names.map(name => ({
    name,
    run: () => {
      started.push(name)
      return new Promise(resolve => releases.set(name, resolve))
    },
  })), OPTIONS)
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(started, ['first', 'second'])
  releases.get('first')('first')
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(started, names)
  releases.get('second')('second')
  releases.get('third')('third')
  assert.equal(await report, names.map(name => `[${name}]\n${name}`).join('\n\n'))
})

test('bounded scheduling fills released slots and preserves report order', async () => {
  const started = []
  const releases = new Map()
  const names = ['first', 'second', 'third', 'fourth']
  const report = verifyLanes(names.map(name => ({
    name,
    run: () => {
      started.push(name)
      return new Promise(resolve => releases.set(name, resolve))
    },
  })), OPTIONS)
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(started, ['first', 'second'])
  releases.get('second')('second')
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(started, ['first', 'second', 'third'])
  releases.get('third')('third')
  await new Promise(resolve => setImmediate(resolve))
  assert.deepEqual(started, names)
  releases.get('fourth')('fourth')
  releases.get('first')('first')
  assert.equal(await report, names.map(name => `[${name}]\n${name}`).join('\n\n'))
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

test('a draining sibling completion cannot start queued lanes after failure', async () => {
  const started = []
  await assert.rejects(verifyLanes([
    { name: 'failed', run: async () => { throw new Error('refusal') } },
    { name: 'running', run: () => new Promise(resolve => setImmediate(() => resolve('complete'))) },
    { name: 'queued', run: async () => { started.push('queued'); return 'unexpected' } },
  ], OPTIONS), error => {
    assert.match(error.message, /\[failed\] FAILED/)
    assert.match(error.message, /\[running\]\ncomplete/)
    assert.match(error.message, /\[queued\] INCOMPLETE/)
    return true
  })
  assert.deepEqual(started, [])
})

test('invalid concurrency limits reject before starting lanes', async () => {
  const started = []
  const limits = [0, -1, 1.5, Infinity, NaN, Number.MAX_SAFE_INTEGER + 1]
  assert.ok(limits.length > 0)
  for (const maxConcurrent of limits) {
    await assert.rejects(verifyLanes([
      { name: 'one', run: async () => { started.push('one'); return 'unexpected' } },
    ], { maxConcurrent }), /concurrency/)
  }
  assert.deepEqual(started, [])
})

test('a failed lane rejects within a bounded margin despite a hung sibling', { timeout: DEADLINE_MS }, async () => {
  const started = performance.now()
  await assert.rejects(verifyLanes([
    { name: 'hung', run: stuck },
    { name: 'youtrackTests', run: async () => { throw new Error('invalid source') } },
  ], OPTIONS), error => {
    assert.match(error.message, /\[youtrackTests\] FAILED\nError: invalid source/)
    assert.match(error.message, /\[hung\] INCOMPLETE/)
    return true
  })
  assert.ok(performance.now() - started < DEADLINE_MS / 2)
})

test('concurrent failures retain every name and command stdout/stderr', async () => {
  const names = ['rust', 'youtrackTests']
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

test('report-all labels every passing lane PASSED', async () => {
  const lanes = ['first', 'second']
  const result = await verifyLanes(lanes.map(name => ({
    name,
    run: async () => name,
  })), { ...OPTIONS, reportAll: true })

  assert.equal(result, '[first] PASSED\nfirst\n\n[second] PASSED\nsecond')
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

test('success waits for every lane and retains declaration order', async () => {
  let finish
  const pending = new Promise(resolve => { finish = resolve })
  let settled = false
  const result = verifyLanes([
    { name: 'slow', run: () => pending },
    { name: 'fast', run: async () => 'second' },
  ], OPTIONS).then(value => { settled = true; return value })
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(settled, false)
  finish('first')
  assert.equal(await result, '[slow]\nfirst\n\n[fast]\nsecond')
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

test('synchronous exceptions and late rejections are handled', async () => {
  let rejectLate
  const late = new Promise((resolve, reject) => { rejectLate = reject })
  await assert.rejects(verifyLanes([
    { name: 'sync', run: () => { throw new Error('synchronous refusal') } },
    { name: 'late', run: () => late },
  ], OPTIONS), /\[sync\] FAILED/)
  rejectLate(new Error('late refusal'))
  await new Promise(resolve => setImmediate(resolve))
})

test('empty, duplicate and invalid-deadline inputs cannot pass', async () => {
  await assert.rejects(verifyLanes([], OPTIONS), /nonempty/)
  await assert.rejects(verifyLanes([
    { name: 'same', run: stuck }, { name: 'same', run: stuck },
  ], OPTIONS), /uniquely named/)
  await assert.rejects(verifyLanes([{ name: 'one', run: stuck }], { ...OPTIONS, timeoutMs: Infinity }), /deadlines/)
})


test('drain includes a later failure without waiting for a stuck sibling', { timeout: DEADLINE_MS }, async () => {
  await assert.rejects(verifyLanes([
    { name: 'first', run: async () => { throw new Error('first') } },
    { name: 'later', run: () => new Promise((resolve, reject) => setTimeout(() => reject(new Error('later')), 5)) },
    { name: 'stuck', run: stuck },
  ], { failureDrainMs: 50, timeoutMs: DEADLINE_MS, maxConcurrent: 3 }), error => {
    assert.match(error.message, /\[first\] FAILED/)
    assert.match(error.message, /\[later\] FAILED/)
    assert.match(error.message, /\[stuck\] INCOMPLETE/)
    return true
  })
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

test('a nested report keeps an exec failure and its sibling untouched', async () => {
  const execError = Object.assign(new Error('exec failed'), {
    stdout: `sh: 1: ${STALE_ID}: not found`, stderr: '',
  })
  const inner = () => verifyLanes([
    { name: 'exec', run: async () => { throw execError } },
    { name: 'sibling', run: async () => { throw new Error('sibling red') } },
  ], { ...OPTIONS, reportAll: true })
  let innerMessage
  await assert.rejects(inner(), error => { innerMessage = error.message; return true })
  await assert.rejects(verifyLanes([{ name: 'outer', run: inner }], OPTIONS), error => {
    assert.ok(error.message.includes(innerMessage))
    assert.ok(!error.message.includes(`${STALE_ENGINE_REFERENCE}:`))
    return true
  })
})

test('unbounded lanes start at once and leave the bounded slots free', async () => {
  const started = []
  const release = []
  const gated = name => () => new Promise(resolve => {
    started.push(name)
    release.push(() => resolve(name))
  })
  const run = verifyLanes(['heavy', 'second', 'third', 'light'].map(name => ({ name, run: gated(name) })), {
    ...OPTIONS, maxConcurrent: 1, unboundedNames: new Set(['light']),
  })
  await new Promise(resolve => setTimeout(resolve, 10))
  assert.deepEqual(started, ['light', 'heavy'])
  while (started.length < 4 || release.length > 0) {
    release.shift()?.()
    await new Promise(resolve => setTimeout(resolve, 5))
  }
  assert.deepEqual(started, ['light', 'heavy', 'second', 'third'])
  await run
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

test('lane filter selects a subset in inventory order and rejects unknown or repeated names', () => {
  assert.deepEqual(selectLanes(VERIFY_LANE_NAMES, ''), VERIFY_LANE_NAMES)
  assert.deepEqual(selectLanes(VERIFY_LANE_NAMES, 'muslClippy,rust'), ['rust', 'muslClippy'])
  assert.throws(() => selectLanes(VERIFY_LANE_NAMES, 'nope'))
  assert.throws(() => selectLanes(VERIFY_LANE_NAMES, 'rust,rust'))
  assert.throws(() => selectLanes(FAST_VERIFY_LANE_NAMES, 'muslClippy'))
})

test('verify-fast adds the hook lane only when hook sources are touched', () => {
  assert.ok(touchesHookSources('crates/a/src/lib.rs\n.claude/hooks/git/pre-push\n'))
  assert.ok(touchesHookSources('tools/shims/cargo'))
  assert.ok(!touchesHookSources('crates/a/src/lib.rs\nci/src/index.ts\n.claude/hooksx\n'))
  assert.ok(!touchesHookSources(''))
})
