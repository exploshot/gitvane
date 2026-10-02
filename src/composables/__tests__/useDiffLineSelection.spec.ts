import { effectScope, shallowRef } from 'vue'
import { describe, expect, it } from 'vitest'

import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { useDiffLineSelection } from '@/composables/useDiffLineSelection'
import type { DiffHunk } from '@/types/generated/bindings'

describe('useDiffLineSelection', () => {
  it('selects only original changed indexes and clears them when the diff refreshes', () => {
    const scope = effectScope()
    const hunks = shallowRef<readonly DiffHunk[]>([mixedHunk])
    const key = shallowRef('repo/target/file')
    const state = scope.run(() => useDiffLineSelection(hunks, key))!
    state.toggle(mixedHunk, 2)
    state.toggle(mixedHunk, 1)
    state.toggle(mixedHunk, 0)
    state.toggle(mixedHunk, 99)
    expect(state.selection(mixedHunk)).toEqual({ id: mixedHunk.selection!.id, lines: { kind: 'lines', lineIndices: [1, 2] } })
    expect(state.count(mixedHunk)).toBe(2)
    hunks.value = [{ ...mixedHunk }]
    expect(state.count(hunks.value[0]!)).toBe(0)
    expect(state.selection(hunks.value[0]!)!.lines).toEqual({ kind: 'wholeHunk' })
    scope.stop()
  })

  it('rejects detached or historical hunks and resets for another context', () => {
    const scope = effectScope()
    const hunks = shallowRef<readonly DiffHunk[]>([mixedHunk])
    const key = shallowRef('first')
    const state = scope.run(() => useDiffLineSelection(hunks, key))!
    state.toggle({ ...mixedHunk }, 1)
    expect(state.count(mixedHunk)).toBe(0)
    state.toggle(mixedHunk, 1)
    expect(state.selected(mixedHunk, 1)).toBe(true)
    key.value = 'second'
    expect(state.selected(mixedHunk, 1)).toBe(false)
    const historical = { ...mixedHunk, selection: null }
    hunks.value = [historical]
    state.toggle(historical, 1)
    expect(state.selection(historical)).toBeNull()
    scope.stop()
  })
})
