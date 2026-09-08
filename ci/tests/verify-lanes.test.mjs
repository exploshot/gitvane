import assert from 'node:assert/strict'
import { test } from 'node:test'
import { verifyLanes } from '../src/verify-lanes.ts'

const DEADLINE_MS = 1000
const OPTIONS = { failureDrainMs: 20, timeoutMs: DEADLINE_MS }
const stuck = () => new Promise(() => {})

test('a failed lane rejects within a bounded margin despite a hung sibling', { timeout: DEADLINE_MS }, async () => {
  const started = performance.now()
  await assert.rejects(verifyLanes([
    { name: 'hung', run: stuck },
    { name: 'eslint', run: async () => { throw new Error('invalid source') } },
  ], OPTIONS), error => {
    assert.match(error.message, /\[eslint\] FAILED\nError: invalid source/)
    assert.match(error.message, /\[hung\] INCOMPLETE/)
    return true
  })
  assert.ok(performance.now() - started < DEADLINE_MS / 2)
})

test('concurrent failures retain every name and command stdout/stderr', async () => {
  const names = ['rust', 'vitest']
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

test('a wholly hung gate times out and names unfinished lanes', { timeout: DEADLINE_MS }, async () => {
  await assert.rejects(verifyLanes([{ name: 'blocked', run: stuck }], {
    failureDrainMs: 10, timeoutMs: 30,
  }), /\[blocked\] TIMED OUT/)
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
  await assert.rejects(verifyLanes([]), /nonempty/)
  await assert.rejects(verifyLanes([
    { name: 'same', run: stuck }, { name: 'same', run: stuck },
  ]), /uniquely named/)
  await assert.rejects(verifyLanes([{ name: 'one', run: stuck }], { timeoutMs: Infinity }), /deadlines/)
})


test('drain includes a later failure without waiting for a stuck sibling', { timeout: DEADLINE_MS }, async () => {
  await assert.rejects(verifyLanes([
    { name: 'first', run: async () => { throw new Error('first') } },
    { name: 'later', run: () => new Promise((resolve, reject) => setTimeout(() => reject(new Error('later')), 5)) },
    { name: 'stuck', run: stuck },
  ], { failureDrainMs: 50, timeoutMs: DEADLINE_MS }), error => {
    assert.match(error.message, /\[first\] FAILED/)
    assert.match(error.message, /\[later\] FAILED/)
    assert.match(error.message, /\[stuck\] INCOMPLETE/)
    return true
  })
})
