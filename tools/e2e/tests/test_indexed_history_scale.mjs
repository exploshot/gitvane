import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import test from 'node:test'
import vm from 'node:vm'

const SOURCE = resolve(import.meta.dirname, '../../benchmarks/indexed_history_scale.js')
const COUNT = 1_000_000
const SEEK_FRACTION = 0.9
const TARGET = Math.floor(COUNT * SEEK_FRACTION)
const ROW_HEIGHT = 28
const TRACK_HEIGHT = 4_000_000
const VIEWPORT_HEIGHT = 560
const PATH = '/repo'
const PROFILE = 'debug'

function harness(indexStatus = { indexedCount: COUNT, totalCount: COUNT, isComplete: true }, clockStep = 1, mountedRows = 1, controlWaits = 0) {
  let elapsed = 0
  let opened = false
  let scrolled = false
  let controlChecks = 0
  const calls = []
  const row = {
    getAttribute(name) {
      assert.equal(name, 'data-index-row')
      return String(TARGET)
    },
    getBoundingClientRect: () => ({ height: ROW_HEIGHT }),
  }
  const track = { getBoundingClientRect: () => ({ height: TRACK_HEIGHT }) }
  const container = {
    clientHeight: VIEWPORT_HEIGHT,
    scrollTop: 0,
    dispatchEvent() { scrolled = true },
    querySelector(selector) {
      if (selector === '[data-ui="indexed-history-track"]') return track
      assert.equal(selector, '[data-index-row]')
      return row
    },
    querySelectorAll(selector) {
      assert.ok(['[data-index-row]', '[data-index-row][data-index-commit-sha]'].includes(selector))
      return scrolled ? Array.from({ length: mountedRows }, () => row) : []
    },
  }
  const document = {
    hasFocus: () => true,
    visibilityState: 'visible',
    querySelector(selector) {
      if (selector === '[data-ui="repo-source.open"]') {
        controlChecks += 1
        return controlChecks <= controlWaits ? null : { disabled: false, click() { opened = true } }
      }
      assert.equal(selector, '[data-ui="indexed-history-scroll"]')
      return opened ? container : null
    },
  }
  const context = {
    document,
    window: { __TAURI_INTERNALS__: { invoke: async (command, args) => {
      calls.push([command, args])
      return indexStatus
    } } },
    navigator: { userAgent: 'test' },
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    performance: { now: () => (elapsed += clockStep) },
    requestAnimationFrame: callback => callback(),
    setTimeout: callback => callback(),
    Event,
  }
  vm.runInNewContext(readFileSync(SOURCE, 'utf8'), context)
  return { context, container, calls }
}

test('bundled probe opens through the app and reads typed index status', async () => {
  const { context, calls } = harness(undefined, 1, 1, 1)
  const opened = await context.window.gitvaneScaleBenchmark.open(PATH, PROFILE)
  assert.equal(opened.kind, 'open')
  assert.equal(opened.indexedCommits, COUNT)
  assert.equal(opened.trackHeight, TRACK_HEIGHT)
  assert.equal(calls.length, 1)
  assert.equal(calls[0][0], 'get_commit_index_status')
  assert.equal(JSON.stringify(calls[0][1]), JSON.stringify({ repoPath: PATH, seedFilter: null, retryFailed: false }))
})

test('deep seek accepts a hydrated indexed commit row in a bounded window', async () => {
  const { context, container } = harness()
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  const result = await benchmark.seek(PATH)
  assert.equal(result.kind, 'seek')
  assert.equal(result.target, TARGET)
  assert.equal(result.mounted, 1)
  assert.ok(result.milliseconds < 500)
  assert.equal(container.scrollTop, (TRACK_HEIGHT - VIEWPORT_HEIGHT) * SEEK_FRACTION)
})

test('an incomplete index cannot report an open result', async () => {
  const { context, calls } = harness({ indexedCount: COUNT, totalCount: COUNT, isComplete: false }, 100_000)
  await assert.rejects(context.window.gitvaneScaleBenchmark.open(PATH, PROFILE), /History indexing did not complete/)
  assert.equal(calls.length, 2)
})

test('deep seek rejects a mounted window above the viewport bound', async () => {
  const { context } = harness({ indexedCount: COUNT, totalCount: COUNT, isComplete: true }, 1, 50)
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  await assert.rejects(benchmark.seek(PATH), /Mounted 50 of at most 38 viewport rows/)
})

test('deep seek rejects a hydrated row at the 500 ms limit', async () => {
  const { context } = harness({ indexedCount: COUNT, totalCount: COUNT, isComplete: true }, 250)
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  await assert.rejects(benchmark.seek(PATH), /within 500ms/)
})
