import { describe, expect, it } from 'vitest'

import { appendPendingEdge } from '@/composables/graphPendingEdges'

describe('pending graph edges', () => {
  it('appends child rows to the same parent array', () => {
    const childCount = 4096
    const parent = 'shared-parent'
    const pending = new Map<string, number[]>()
    const expectedRows = Array.from({ length: childCount }, (_, index) => index)

    appendPendingEdge(pending, parent, expectedRows[0]!)
    const children = pending.get(parent)
    expectedRows.slice(1).forEach(childRow => appendPendingEdge(pending, parent, childRow))

    expect(children?.length).toBeGreaterThan(0)
    expect(pending.get(parent)).toBe(children)
    expect(children).toEqual(expectedRows)
  })
})
