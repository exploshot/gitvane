import { ref, watch } from 'vue'

import type { StashLoadState } from '@/stores/stash'
import type { StashEntry } from '@/types/generated/bindings'

type StashIdentity = Pick<StashEntry, 'index' | 'oid'>

const sameStash = (left: StashIdentity, right: StashIdentity): boolean => left.index === right.index && left.oid === right.oid

export function useStashDropConfirmation(stashes: () => readonly StashEntry[], state: () => StashLoadState) {
  const confirming = ref<StashIdentity | null>(null)

  function cancel(): void { confirming.value = null }
  function isConfirming(entry: StashIdentity): boolean {
    return confirming.value !== null && sameStash(confirming.value, entry)
  }
  function request(entry: StashIdentity): void {
    if (state() !== 'ready') return
    confirming.value = { index: entry.index, oid: entry.oid }
  }
  function confirm(entry: StashIdentity): boolean {
    if (state() !== 'ready' || !isConfirming(entry) || !stashes().some(current => sameStash(current, entry))) return false
    confirming.value = null
    return true
  }

  watch(() => stashes().map(entry => `${entry.index}:${entry.oid}`), () => {
    const pending = confirming.value
    if (pending !== null && !stashes().some(entry => sameStash(entry, pending))) cancel()
  }, { flush: 'sync' })
  watch(state, current => { if (current !== 'ready') cancel() }, { flush: 'sync' })

  return { isConfirming, request, cancel, confirm }
}
