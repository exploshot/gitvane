import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import test from 'node:test'
import vm from 'node:vm'

const SOURCE = resolve(import.meta.dirname, '../../benchmarks/indexed_history_scale.js')
const COUNT = 1_000_000
const SEEK_FRACTION = 0.9
const TARGET = Math.floor(COUNT * SEEK_FRACTION)
const ROW_HEIGHT = 40
const VIEWPORT_HEIGHT = 560
const VISIBLE_ROW_PADDING = 10

test('deep seek accepts a mounted indexed commit row', async () => {
  let elapsed = 0
  let scrolled = false
  const attributes = { 'data-index-row': String(TARGET), 'data-index-commit-sha': 'a'.repeat(40) }
  const row = {
    getAttribute(name) {
      assert.ok(Object.hasOwn(attributes, name), name)
      return attributes[name]
    },
  }
  const container = {
    clientHeight: VIEWPORT_HEIGHT,
    scrollTop: 0,
    dispatchEvent() { scrolled = true },
    querySelectorAll(selector) {
      if (selector === '[data-index-row]') return scrolled ? [row] : []
      if (selector === '[data-index-row][data-index-commit-sha]') return scrolled ? [row] : []
      return []
    },
  }
  const document = {
    hasFocus: () => true,
    visibilityState: 'visible',
    querySelector: () => container,
  }
  const modules = {
    '/src/composables/useRepositoryNavigation.ts': { useRepositoryNavigation: () => ({}) },
    '/src/composables/useRepositoryPath.ts': { canonicalRepositoryPath: path => path },
    '/src/stores/historyProgress.ts': { useHistoryProgressStore: () => ({ repositories: { '/repo': { indexedCount: COUNT, totalCount: COUNT, isComplete: true } } }) },
    '/src/stores/repository.ts': { useRepositoryStore: () => ({ repoPath: '/repo' }) },
    '/src/composables/useIndexedHistory.ts': { INDEX_ROW_HEIGHT: ROW_HEIGHT, INDEX_TRACK_LIMIT: 1_000_000, physicalScroll: logical => logical },
    '/src/constants/indexedHistory.ts': { INDEX_VISIBLE_ROW_PADDING: VISIBLE_ROW_PADDING },
  }
  const source = readFileSync(SOURCE, 'utf8').replaceAll('await import(', 'await mockImport(')
  const context = {
    mockImport: async path => {
      assert.ok(Object.hasOwn(modules, path), path)
      return modules[path]
    },
    document,
    window: {},
    navigator: { userAgent: 'test' },
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    performance: { now: () => ++elapsed },
    requestAnimationFrame: callback => callback(),
    Event,
  }
  await vm.runInNewContext(source, context)
  const result = await context.window.gitvaneScaleBenchmark.seek('/repo')
  assert.equal(result.kind, 'seek')
  assert.equal(result.target, TARGET)
  assert.equal(result.mounted, 1)
})
