import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import test from 'node:test'
import vm from 'node:vm'

const SOURCE = resolve(import.meta.dirname, '../../benchmarks/indexed_history_scale.js')
const REPOSITORY_ROOT = resolve(import.meta.dirname, '../../..')
const GENERATED_PREFIX = '/src/types/generated/'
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
    '/src/stores/backgroundTasks.ts': { useBackgroundTasksStore: () => ({ tasks: [], failures: [] }) },
    '/src/types/generated/bindings.ts': { commands: { getCommitIndexStatus: async () => ({ status: 'ok', data: { snapshot: 'scale', indexedCount: COUNT, totalCount: COUNT, isComplete: true } }) } },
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

test('every module the benchmark imports exists in the repository', () => {
  const source = readFileSync(SOURCE, 'utf8')
  const imported = [...source.matchAll(/await import\('([^']+)'\)/g)].map(match => match[1])
  assert.ok(imported.length >= 7, `expected at least 7 benchmark imports, got ${imported.length}`)
  const checked = imported.filter(path => !path.startsWith(GENERATED_PREFIX))
  assert.ok(checked.length >= 6, `expected at least 6 checked imports, got ${checked.length}`)
  const missing = checked.filter(path => !existsSync(resolve(REPOSITORY_ROOT, path.slice(1))))
  assert.deepEqual(missing, [])
})

test('a failed indexing task stops the benchmark wait with its message', async () => {
  const modules = {
    '/src/composables/useRepositoryNavigation.ts': { useRepositoryNavigation: () => ({}) },
    '/src/composables/useRepositoryPath.ts': { canonicalRepositoryPath: path => path },
    '/src/stores/backgroundTasks.ts': { useBackgroundTasksStore: () => ({ tasks: [], failures: [{ kind: 'indexing', repoPath: '/repo', message: 'index unavailable' }] }) },
    '/src/types/generated/bindings.ts': { commands: { getCommitIndexStatus: async () => assert.fail('status must not be read after a failure') } },
    '/src/stores/repository.ts': { useRepositoryStore: () => ({ repoPath: '/repo' }) },
    '/src/composables/useIndexedHistory.ts': { INDEX_ROW_HEIGHT: ROW_HEIGHT, INDEX_TRACK_LIMIT: 1_000_000, physicalScroll: logical => logical },
    '/src/constants/indexedHistory.ts': { INDEX_VISIBLE_ROW_PADDING: VISIBLE_ROW_PADDING },
  }
  const source = readFileSync(SOURCE, 'utf8').replaceAll('await import(', 'await mockImport(')
  let elapsed = 0
  const context = {
    mockImport: async path => {
      assert.ok(Object.hasOwn(modules, path), path)
      return modules[path]
    },
    document: { querySelector: () => null },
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
  await assert.rejects(context.window.gitvaneScaleBenchmark.seek('/repo'), /History indexing failed: index unavailable/)
})
