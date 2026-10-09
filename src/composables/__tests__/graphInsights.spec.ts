import { expect, it } from 'vitest'
import { graphDateBounds, graphDateWindow } from '@/composables/graphInsights'
import { GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'

it('maps minimap bins to an inclusive date interval and handles an empty brush', () => {
  const bins = Array.from({ length: GRAPH_MINIMAP_MAX_BINS }, (_, index) => ({
    startTimestamp: Math.ceil(101 * index / GRAPH_MINIMAP_MAX_BINS), count: 1,
  }))
  expect(bins.length).toBeGreaterThan(0)
  const map = { snapshot: 'snapshot', indexedCount: bins.length, earliestTimestamp: 0, latestTimestamp: 100, bins }
  expect(graphDateBounds(map, 0, 0)).toEqual([0, 1])
  expect(graphDateBounds(map, 1, 1)).toEqual([2, 3])
  expect(graphDateBounds(map, bins.length - 1, bins.length - 1)).toEqual([100, 100])
  expect(graphDateBounds(map, 1, 0)).toBeNull()
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 2 }))
    .toEqual({ first: 1, count: 2 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: null, lastPosition: null }))
    .toEqual({ first: 0, count: 0 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 3 }))
    .toEqual({ first: 0, count: 0 })
})

it('keeps every timestamp inside its computed minimap bin and ignores supplied starts', () => {
  const earliestTimestamp = 0
  const latestTimestamp = 100
  const bins = Array.from({ length: GRAPH_MINIMAP_MAX_BINS }, () => ({ startTimestamp: -1, count: 0 }))
  expect(bins.length).toBeGreaterThan(0)
  const map = { snapshot: 'snapshot', indexedCount: 0, earliestTimestamp, latestTimestamp, bins }
  for (let timestamp = earliestTimestamp; timestamp <= latestTimestamp; timestamp += 1) {
    const index = Math.floor((timestamp - earliestTimestamp) * bins.length / (latestTimestamp - earliestTimestamp + 1))
    const bounds = graphDateBounds(map, index, index)
    expect(bounds).not.toBeNull()
    expect(bounds?.[0]).toBeLessThanOrEqual(timestamp)
    expect(bounds?.[1]).toBeGreaterThanOrEqual(timestamp)
  }
})
