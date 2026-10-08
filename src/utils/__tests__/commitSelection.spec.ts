import { describe, expect, it } from 'vitest'

import { commitRange, commitSelectionGesture, toggleComparePartner } from '@/utils/commitSelection'

const ORDER = ['a', 'b', 'c', 'd', 'e'] as const
const RANGE_SPAN = 3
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
    expect(commitRange(ORDER, 'b', 'd')).toEqual(['b', 'c', 'd'])
    expect(commitRange(ORDER, 'd', 'b')).toEqual(['b', 'c', 'd'])
    expect(commitRange(ORDER, 'b', 'd')).toHaveLength(RANGE_SPAN)
  })

  it('falls back to the two endpoints when either is outside the loaded order', () => {
    expect(commitRange(ORDER, 'b', 'missing')).toEqual(['b', 'missing'])
  })

  it('toggles the compare partner off when the same commit is chosen again', () => {
    expect(toggleComparePartner(null, 'a')).toBe('a')
    expect(toggleComparePartner('a', 'a')).toBeNull()
    expect(toggleComparePartner('a', 'b')).toBe('b')
  })
})
