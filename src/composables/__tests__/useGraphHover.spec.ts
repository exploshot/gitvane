import { effectScope, ref, shallowRef } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { GRAPH_HOVER_DELAY_MS, GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { useGraphHover } from '@/composables/useGraphHover'

beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())

describe('loaded graph hover', () => {
  it('includes both merge parents, stops at unloaded ancestors, and caches the same identity', () => {
    const scope = effectScope()
    const nodes = ref([{ sha: 'merge', parents: ['left', 'right'] }, { sha: 'left', parents: ['root'] }, { sha: 'right', parents: ['root'] }, { sha: 'root', parents: ['unloaded'] }, { sha: 'other', parents: [] }])
    const hover = scope.run(() => useGraphHover(nodes, ref('repo')))!
    hover.enter('merge')
    vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
    const result = hover.ancestry.value!
    expect(result.size).toBe(4)
    expect([...result].sort()).toEqual(['left', 'merge', 'right', 'root'])
    hover.enter('merge')
    vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
    expect(hover.ancestry.value).toBe(result)
    hover.leave()
    expect(hover.ancestry.value).toBeNull()
    scope.stop()
  })

  it('invalidates recycled repository context and recomputes changed loaded ancestry', () => {
    const scope = effectScope()
    const context = ref('repo-a')
    const nodes = ref([{ sha: 'head', parents: ['root'] }])
    const hover = scope.run(() => useGraphHover(nodes, context))!
    hover.enter('head')
    vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
    expect(hover.ancestry.value?.size).toBe(1)
    nodes.value = [...nodes.value, { sha: 'root', parents: [] }]
    expect(hover.ancestry.value).toBeNull()
    hover.enter('head')
    vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
    expect(hover.ancestry.value?.size).toBe(2)
    context.value = 'repo-b'
    expect(hover.ancestry.value).toBeNull()
    scope.stop()
  })
})

it('bounds a large loaded-history hover and does not dim ancestors beyond that boundary', () => {
  const scope = effectScope()
  const nodes = ref(Array.from({ length: GRAPH_HOVER_NODE_LIMIT + 100 }, (_, index) => ({ sha: `${index}`, parents: [`${index + 1}`] })))
  expect(nodes.value.length).toBeGreaterThan(GRAPH_HOVER_NODE_LIMIT)
  const hover = scope.run(() => useGraphHover(nodes, ref('large')))!
  hover.enter('0')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
  expect(hover.ancestry.value?.size).toBe(GRAPH_HOVER_NODE_LIMIT)
  expect(hover.dimUnrelated.value).toBe(false)
  scope.stop()
})

it('never reads node identities beyond the bounded lookup on the first hover', () => {
  const scope = effectScope()
  let reads = 0
  const population = GRAPH_HOVER_NODE_LIMIT * 40
  const nodes = shallowRef(Array.from({ length: population }, (_, index) => ({
    get sha() { reads += 1; if (index >= GRAPH_HOVER_NODE_LIMIT) throw new Error('Unbounded hover lookup'); return `${index}` },
    parents: [`${index + 1}`],
  })))
  expect(nodes.value.length).toBeGreaterThan(GRAPH_HOVER_NODE_LIMIT)
  const hover = scope.run(() => useGraphHover(nodes, ref('huge')))!
  hover.enter('0')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
  expect(hover.ancestry.value?.size).toBe(GRAPH_HOVER_NODE_LIMIT)
  expect(reads).toBe(GRAPH_HOVER_NODE_LIMIT)
  expect(hover.dimUnrelated.value).toBe(false)
  scope.stop()
})

it('requires continuous dwell and restarts only when the target changes', () => {
  const scope = effectScope()
  const hover = scope.run(() => useGraphHover(ref([{ sha: 'a', parents: [] }, { sha: 'b', parents: [] }]), ref('repo')))!
  hover.enter('a')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 1)
  expect(hover.target.value).toBeNull()
  expect(hover.ancestry.value).toBeNull()
  hover.enter('a')
  vi.advanceTimersByTime(1)
  expect(hover.target.value).toBe('a')
  hover.enter('b')
  expect(hover.target.value).toBeNull()
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 1)
  expect(hover.target.value).toBeNull()
  vi.advanceTimersByTime(1)
  expect(hover.target.value).toBe('b')
  hover.leave()
  expect(hover.target.value).toBeNull()
  scope.stop()
})

it.each(['leave', 'context', 'nodes', 'dispose'] as const)('cancels pending ancestry on %s', reason => {
  const scope = effectScope()
  const context = ref('repo')
  const nodes = ref([{ sha: 'a', parents: [] as string[] }])
  const hover = scope.run(() => useGraphHover(nodes, context))!
  hover.enter('a')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 1)
  if (reason === 'leave') hover.leave()
  else if (reason === 'context') context.value = 'other'
  else if (reason === 'nodes') nodes.value = []
  else scope.stop()
  expect(vi.getTimerCount()).toBe(0)
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
  expect(hover.target.value).toBeNull()
  expect(hover.ancestry.value).toBeNull()
  scope.stop()
})

it('does not flash ancestry while crossing rows before the dwell expires', () => {
  const scope = effectScope()
  const hover = scope.run(() => useGraphHover(ref([{ sha: 'a', parents: [] }, { sha: 'b', parents: [] }]), ref('repo')))!
  hover.enter('a')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 1)
  hover.enter('b')
  vi.advanceTimersByTime(1)
  expect(hover.target.value).toBeNull()
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 2)
  expect(hover.target.value).toBeNull()
  hover.leave()
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
  expect(hover.target.value).toBeNull()
  scope.stop()
})

it('dims proven descendants and WIPs when older ancestry leaves the loaded window', () => {
  const scope = effectScope()
  const nodes = ref([
    { sha: 'unknown', parents: ['missing'] },
    { sha: 'older', parents: ['missing'] },
    { sha: 'worktree:/topic', parents: ['newer'] },
    { sha: 'hovered', parents: ['older'] },
    { sha: 'newer', parents: ['hovered'] },
  ])
  const hover = scope.run(() => useGraphHover(nodes, ref('repo')))!
  hover.enter('hovered')
  vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS - 1)
  expect(hover.dimmed.value.size).toBe(0)
  vi.advanceTimersByTime(1)
  expect(hover.dimUnrelated.value).toBe(false)
  expect(hover.ancestry.value).toEqual(new Set(['hovered', 'older']))
  expect(hover.dimmed.value).toEqual(new Set(['newer', 'worktree:/topic']))
  hover.leave()
  expect(hover.dimmed.value.size).toBe(0)
  scope.stop()
})

describe('graph hover outside the window', () => {
  const exits = [
    { name: 'window blur', exit: () => window.dispatchEvent(new Event('blur')) },
    { name: 'pointer leaving the document', exit: () => document.dispatchEvent(new MouseEvent('mouseout', { relatedTarget: null })) },
  ] as const

  it('clears the dimmed lineage when the window loses the pointer or focus', () => {
    let dimmedBeforeExit = 0
    for (const { exit } of exits) {
      const scope = effectScope()
      const nodes = ref([{ sha: 'child', parents: ['head'] }, { sha: 'head', parents: ['root'] }, { sha: 'root', parents: [] }])
      const hover = scope.run(() => useGraphHover(nodes, ref('repo')))!
      hover.enter('head')
      vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
      dimmedBeforeExit += hover.dimmed.value.size
      exit()
      expect(hover.target.value).toBeNull()
      expect(hover.dimmed.value.size).toBe(0)
      scope.stop()
    }
    expect(dimmedBeforeExit).toBeGreaterThanOrEqual(exits.length)
  })

  it('keeps the lineage while the pointer moves between rows inside the document', () => {
    const scope = effectScope()
    const nodes = ref([{ sha: 'child', parents: ['head'] }, { sha: 'head', parents: [] }])
    const hover = scope.run(() => useGraphHover(nodes, ref('repo')))!
    hover.enter('head')
    vi.advanceTimersByTime(GRAPH_HOVER_DELAY_MS)
    document.dispatchEvent(new MouseEvent('mouseout', { relatedTarget: document.body }))
    expect(hover.target.value).toBe('head')
    scope.stop()
  })
})
