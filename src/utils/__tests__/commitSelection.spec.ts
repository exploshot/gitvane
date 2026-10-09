import { describe, expect, it } from 'vitest'

import { commitRange, commitSelectionGesture, toggleComparePartner } from '@/utils/commitSelection'

const ORDER = ['a', 'b', 'c', 'd', 'e'] as const
const RANGE_SPAN = 3
const INDEXED_RANGE_POPULATION = 8_192
const RANGE_BATCH_SIZE = 1_024
const NO_MODIFIERS = { shiftKey: false, ctrlKey: false, metaKey: false }

describe('commit selection gestures', () => {
  it('maps Shift to a range and Ctrl or Cmd to compare toggling, never the same gesture', () => {
    const gestures = [
      commitSelectionGesture(NO_MODIFIERS),
      commitSelectionGesture({ ...NO_MODIFIERS, shiftKey: true }),
      commitSelectionGesture({ ...NO_MODIFIERS, ctrlKey: true }),
      commitSelectionGesture({ ...NO_MODIFIERS, metaKey: true }),
    ]
    expect(gestures).toEqual(['replace', 'range', 'toggleCompare', 'toggleCompare'])
    expect(gestures[1]).not.toBe(gestures[2])
  })

  it('keeps Shift as a range even when Ctrl or Cmd is also held', () => {
    expect(commitSelectionGesture({ shiftKey: true, ctrlKey: true, metaKey: true })).toBe('range')
  })

  it('spans every commit between anchor and target in either direction', () => {
    expect(commitRange(ORDER, 'b', 'd')).toEqual({ status: 'resolved', shas: ['b', 'c', 'd'] })
    expect(commitRange(ORDER, 'd', 'b')).toEqual({ status: 'resolved', shas: ['b', 'c', 'd'] })
    const result = commitRange(ORDER, 'b', 'd')
    expect(result.status).toBe('resolved')
    if (result.status === 'resolved') expect(result.shas).toHaveLength(RANGE_SPAN)
  })

  it('returns a typed unresolved result when an endpoint is absent', () => {
    expect(commitRange(ORDER, 'b', 'missing')).toEqual({ status: 'unresolved', reason: 'endpoint-missing' })
  })

  it('resolves ranges from deep indexed row order', () => {
    const indexedOrder = Array.from({ length: INDEXED_RANGE_POPULATION }, (_, index) => `commit-${index}`)
    expect(indexedOrder.length).toBeGreaterThan(RANGE_BATCH_SIZE)
    const result = commitRange(indexedOrder, 'commit-6900', 'commit-6910')
    expect(result.status).toBe('resolved')
    if (result.status === 'resolved') {
      expect(result.shas).toEqual(indexedOrder.slice(6900, 6911))
      expect(result.shas).toHaveLength(11)
    }
  })

  it('toggles the compare partner off when the same commit is chosen again', () => {
    expect(toggleComparePartner(null, 'a')).toBe('a')
    expect(toggleComparePartner('a', 'a')).toBeNull()
    expect(toggleComparePartner('a', 'b')).toBe('b')
  })
})
