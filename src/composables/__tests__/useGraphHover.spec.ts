import { effectScope, ref, shallowRef } from 'vue'
import { describe, expect, it } from 'vitest'
import { GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { useGraphHover } from '@/composables/useGraphHover'

describe('loaded graph hover', () => {
  it('includes both merge parents, stops at unloaded ancestors, and caches the same identity', () => {
    const scope = effectScope()
    const nodes = ref([{ sha: 'merge', parents: ['left', 'right'] }, { sha: 'left', parents: ['root'] }, { sha: 'right', parents: ['root'] }, { sha: 'root', parents: ['unloaded'] }, { sha: 'other', parents: [] }])
    const hover = scope.run(() => useGraphHover(nodes, ref('repo')))!
    hover.enter('merge')
    const result = hover.ancestry.value!
    expect(result.size).toBe(4)
    expect([...result].sort()).toEqual(['left', 'merge', 'right', 'root'])
    hover.enter('merge')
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
    expect(hover.ancestry.value?.size).toBe(1)
    nodes.value = [...nodes.value, { sha: 'root', parents: [] }]
    expect(hover.ancestry.value).toBeNull()
    hover.enter('head')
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
  expect(hover.ancestry.value?.size).toBe(GRAPH_HOVER_NODE_LIMIT)
  expect(reads).toBe(GRAPH_HOVER_NODE_LIMIT)
  expect(hover.dimUnrelated.value).toBe(false)
  scope.stop()
})
