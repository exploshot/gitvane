import { expect, it } from 'vitest'
import { graphDateBounds, graphDateWindow } from '@/composables/graphInsights'

it('maps minimap bins to an inclusive date interval and handles an empty brush', () => {
  const bins = [{ startTimestamp: 100, count: 1 }, { startTimestamp: 200, count: 2 }]
  expect(bins.length).toBeGreaterThan(0)
  const map = { snapshot: 'snapshot', indexedCount: 3, earliestTimestamp: 100, latestTimestamp: 300, bins }
  expect(graphDateBounds(map, 0, 0)).toEqual([100, 199])
  expect(graphDateBounds(map, 1, 1)).toEqual([200, 300])
  expect(graphDateBounds(map, 1, 0)).toBeNull()
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 2 }))
    .toEqual({ first: 1, count: 2 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: null, lastPosition: null }))
    .toEqual({ first: 0, count: 0 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 3 }))
    .toEqual({ first: 0, count: 0 })
})
