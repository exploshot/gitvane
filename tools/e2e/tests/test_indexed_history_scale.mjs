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

function harness(indexStatus = { indexedCount: COUNT, totalCount: COUNT, isComplete: true }, clockStep = 1, mountedRows = 1, controlWaits = 0, options = {}) {
  let elapsed = 0
  let activePath = options.restoredPath ?? null
  let openFrames = 0
  let frames = 0
  let uiPauses = 0
  let uiReady = options.uiReadyAfterPauses === undefined
  let hydrated = options.hydrateAfterPauses === undefined
  let scrolled = false
  let controlChecks = 0
  const calls = []
  const events = []
  const targetScrollTop = (TRACK_HEIGHT - VIEWPORT_HEIGHT) * SEEK_FRACTION
  let renderedAtTarget = options.startAtTarget ?? false
  const row = {
    getAttribute(name) {
      assert.equal(name, 'data-index-row')
      return String(renderedAtTarget ? TARGET : 0)
    },
    getBoundingClientRect: () => ({ height: ROW_HEIGHT }),
  }
  const track = { getBoundingClientRect: () => ({ height: TRACK_HEIGHT }) }
  const container = {
    clientHeight: VIEWPORT_HEIGHT,
    scrollTop: options.startAtTarget ? targetScrollTop : 0,
    dispatchEvent() { scrolled = true; events.push(`scroll:${this.scrollTop}`) },
    getAttribute(name) {
      if (name === 'data-repo-path') return activePath
      if (name === 'data-index-complete') return uiReady ? 'true' : 'false'
      if (name === 'data-indexed-count') return String(uiReady ? COUNT : COUNT - 1)
      throw Error(`Unexpected attribute ${name}`)
    },
    querySelector(selector) {
      if (selector === '[data-ui="indexed-history-track"]') return track
      if (selector === '[data-index-row][data-index-commit-sha]') return uiReady && hydrated ? row : null
      assert.equal(selector, '[data-index-row]')
      return row
    },
    querySelectorAll(selector) {
      assert.ok(['[data-index-row]', '[data-index-row][data-index-commit-sha]'].includes(selector))
      return scrolled ? Array.from({ length: mountedRows }, () => row) : []
    },
  }
  const selection = {
    disabled: false,
    click() { this.disabled = true; events.push('click') },
    getAttribute(name) {
      assert.equal(name, 'data-open-result')
      return this.openResult ?? 'idle'
    },
  }
  function advance() {
    if (selection.disabled) {
      openFrames += 1
      if (openFrames >= (options.openFrames ?? 1)) {
        selection.disabled = false
        selection.openResult = options.openResult ?? 'opened'
        activePath = options.openPath ?? PATH
        events.push('settled')
      }
    }
  }
  const document = {
    hasFocus: () => true,
    visibilityState: 'visible',
    querySelector(selector) {
      if (selector === '[data-ui="repo-source.open"]') {
        controlChecks += 1
        return controlChecks <= controlWaits ? null : selection
      }
      assert.equal(selector, '[data-ui="indexed-history-scroll"]')
      return activePath === null ? null : container
    },
  }
  const context = {
    document,
    window: { __TAURI_INTERNALS__: { invoke: async (command, args) => {
      events.push('status')
      calls.push([command, args])
      return indexStatus
    } } },
    navigator: { userAgent: 'test' },
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    performance: { now: () => (elapsed += clockStep) },
    requestAnimationFrame: callback => {
      frames += 1
      advance()
      renderedAtTarget = options.stuckAtTarget ? true : container.scrollTop > 0
      if (frames === options.switchAtFrame) activePath = '/other'
      callback()
    },
    setTimeout: callback => {
      advance()
      uiPauses += 1
      if (!uiReady && uiPauses >= options.uiReadyAfterPauses) { uiReady = true; events.push('ui-ready') }
      if (!hydrated && uiPauses >= options.hydrateAfterPauses) { hydrated = true; events.push('hydrated') }
      callback()
    },
    Event,
  }
  vm.runInNewContext(readFileSync(SOURCE, 'utf8'), context)
  return { context, container, calls, events, activate: path => { activePath = path } }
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

test('restored history waits for Open to settle and the requested repository to become active', async () => {
  const { context, events, calls } = harness(undefined, 1, 1, 0, { restoredPath: '/restored', openFrames: 3 })
  const opened = await context.window.gitvaneScaleBenchmark.open(PATH, PROFILE)
  assert.equal(opened.path, PATH)
  assert.equal(calls.length, 1)
  assert.ok(events.indexOf('settled') < events.indexOf('status'))
})

test('a failed Open cannot reuse an already restored viewport for the same repository', async () => {
  const { context, calls } = harness(undefined, 1, 1, 0, { restoredPath: PATH, openResult: 'failed' })
  await assert.rejects(context.window.gitvaneScaleBenchmark.open(PATH, PROFILE), /Repository Open did not succeed/)
  assert.equal(calls.length, 0)
})

test('a cancelled Open cannot reuse an already restored viewport for the same repository', async () => {
  const { context, calls } = harness(undefined, 1, 1, 0, { restoredPath: PATH, openResult: 'cancelled' })
  await assert.rejects(context.window.gitvaneScaleBenchmark.open(PATH, PROFILE), /Repository Open did not succeed/)
  assert.equal(calls.length, 0)
})

test('a restored viewport for another repository cannot satisfy Open or seek', async () => {
  const { context, calls } = harness(undefined, 100_000, 1, 0, { restoredPath: '/restored', openPath: '/other' })
  await assert.rejects(context.window.gitvaneScaleBenchmark.open(PATH, PROFILE), /History indexing did not complete/)
  assert.equal(calls.length, 0)
  const ready = harness()
  const benchmark = ready.context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  ready.activate('/other')
  await assert.rejects(benchmark.seek(PATH), /benchmark repository is not the active tab/)
})

test('deep seek stops when another repository becomes active during a frame', async () => {
  const { context } = harness(undefined, 1, 1, 0, { switchAtFrame: 2 })
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  await assert.rejects(benchmark.seek(PATH), /benchmark repository is not the active tab/)
})

test('Open waits for the completed index and hydrated rows in the target viewport', async () => {
  const { context, calls, events } = harness(undefined, 1, 1, 0, { uiReadyAfterPauses: 2, hydrateAfterPauses: 3 })
  const opened = await context.window.gitvaneScaleBenchmark.open(PATH, PROFILE)
  assert.equal(opened.indexedCommits, COUNT)
  assert.equal(calls.length, 4)
  assert.ok(events.indexOf('ui-ready') < events.lastIndexOf('status'))
  assert.ok(events.indexOf('hydrated') < events.lastIndexOf('status'))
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

test('deep seek moves away from a restored target before timing the target seek', async () => {
  const { context, events } = harness(undefined, 1, 1, 0, { restoredPath: PATH, startAtTarget: true })
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  const result = await benchmark.seek(PATH)
  assert.equal(result.kind, 'seek')
  assert.deepEqual(events.filter(event => event.startsWith('scroll:')), [`scroll:0`, `scroll:${(TRACK_HEIGHT - VIEWPORT_HEIGHT) * SEEK_FRACTION}`])
})

test('deep seek rejects a viewport that still renders the target after resetting scroll', async () => {
  const { context } = harness(undefined, 1_000, 1, 0, { restoredPath: PATH, startAtTarget: true, stuckAtTarget: true })
  const benchmark = context.window.gitvaneScaleBenchmark
  benchmark.startOpen(PATH, PROFILE)
  while (benchmark.openStatus().kind === 'pending') await Promise.resolve()
  await assert.rejects(benchmark.seek(PATH), /History viewport did not move away from the seek target/)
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
