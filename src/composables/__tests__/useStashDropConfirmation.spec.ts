import { describe, expect, it } from 'vitest'
import { nextTick, ref } from 'vue'

import { useStashDropConfirmation } from '@/composables/useStashDropConfirmation'
import type { StashLoadState } from '@/stores/stash'
import type { StashEntry } from '@/types/generated/bindings'

function stashEntry(overrides: Partial<StashEntry> = {}): StashEntry {
  return { index: 0, message: 'wip', oid: 'a'.repeat(40), parentOid: 'f'.repeat(40), untrackedParentOid: null, branchName: 'main', createdAt: null, ...overrides }
}

function harness(initial: StashEntry[], state: StashLoadState = 'ready') {
  const stashes = ref(initial)
  const loadState = ref<StashLoadState>(state)
  return { stashes, loadState, drop: useStashDropConfirmation(() => stashes.value, () => loadState.value) }
}

describe('useStashDropConfirmation', () => {
  it('confirms only the requested reflog index when two entries share an oid', () => {
    const oid = 'd'.repeat(40)
    const entries = [stashEntry({ index: 0, oid }), stashEntry({ index: 1, oid })]
    const { drop } = harness(entries)
    drop.request(entries[1]!)
    expect(entries.filter(entry => drop.isConfirming(entry))).toEqual([entries[1]])
    expect(drop.confirm(entries[0]!)).toBe(false)
    expect(drop.confirm(entries[1]!)).toBe(true)
    expect(entries.filter(entry => drop.isConfirming(entry))).toHaveLength(0)
  })

  it('refuses a request while the listing is not ready', () => {
    const entry = stashEntry()
    const { drop } = harness([entry], 'loading')
    drop.request(entry)
    expect(drop.isConfirming(entry)).toBe(false)
    expect(drop.confirm(entry)).toBe(false)
  })

  it('invalidates the confirmation when another stash takes the confirmed index', async () => {
    const original = stashEntry()
    const { stashes, drop } = harness([original])
    drop.request(original)
    stashes.value = [stashEntry({ oid: 'b'.repeat(40) }), { ...original, index: 1 }]
    await nextTick()
    expect(stashes.value.filter(entry => drop.isConfirming(entry))).toHaveLength(0)
    expect(drop.confirm(original)).toBe(false)
  })

  it.each(['loading', 'error'] as const)('drops a pending confirmation when a refresh is %s', async state => {
    const entry = stashEntry()
    const { loadState, drop } = harness([entry])
    drop.request(entry)
    loadState.value = state
    await nextTick()
    loadState.value = 'ready'
    expect(drop.isConfirming(entry)).toBe(false)
    expect(drop.confirm(entry)).toBe(false)
  })

  it('cancels without confirming', () => {
    const entry = stashEntry()
    const { drop } = harness([entry])
    drop.request(entry)
    drop.cancel()
    expect(drop.confirm(entry)).toBe(false)
  })
})
