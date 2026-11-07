import { defineStore } from 'pinia'
import { ref } from 'vue'

import { queryProfileWriterState } from '@/api/profileWriter'
import { MESSAGE_COPY } from '@/constants/messages'
import { PROFILE_WRITER_COPY, PROFILE_WRITER_MESSAGE_KEY, PROFILE_WRITER_POLL_INTERVAL_MS,
  PROFILE_WRITER_REFRESH_FAILURE_KEY, PROFILE_WRITER_REFRESH_FAILURE_KIND } from '@/constants/profileWriter'
import { useMessagesStore } from '@/stores/messages'
import type { ProfileWriterState } from '@/types/generated/bindings'
import { errorMessage, isNonFailureOperation } from '@/utils/ipcError'

function sameState(left: ProfileWriterState, right: ProfileWriterState): boolean {
  if (left.kind !== right.kind) return false
  return left.kind !== 'unknown' || (right.kind === 'unknown' && left.cause === right.cause)
}

export const useProfileWriterStore = defineStore('profileWriter', () => {
  const state = ref<ProfileWriterState | null>(null)
  const messages = useMessagesStore()
  let timer: ReturnType<typeof setInterval> | undefined
  let inFlight: Promise<void> | undefined

  function publishTransition(next: ProfileWriterState): void {
    messages.add({
      key: PROFILE_WRITER_MESSAGE_KEY,
      severity: next.kind === 'unknown' ? 'warning' : 'info',
      source: PROFILE_WRITER_COPY.source,
      text: PROFILE_WRITER_COPY.transition(next),
    })
  }

  function refresh(): Promise<void> {
    inFlight ??= performRefresh().finally(() => { inFlight = undefined })
    return inFlight
  }

  async function performRefresh(): Promise<void> {
    try {
      const next = await queryProfileWriterState()
      const previous = state.value
      state.value = next
      if (previous === null ? next.kind !== 'alone' : !sameState(previous, next)) publishTransition(next)
    } catch (reason) {
      if (isNonFailureOperation(reason)) return
      messages.add({
        key: PROFILE_WRITER_REFRESH_FAILURE_KEY,
        failure: { kind: PROFILE_WRITER_REFRESH_FAILURE_KIND },
        severity: 'error',
        source: PROFILE_WRITER_COPY.source,
        text: PROFILE_WRITER_COPY.refreshFailed,
        detail: errorMessage(reason, MESSAGE_COPY.runtimeFailure),
      })
    }
  }

  function start(): void {
    if (timer !== undefined) return
    void refresh()
    timer = setInterval(() => { void refresh() }, PROFILE_WRITER_POLL_INTERVAL_MS)
  }

  function stop(): void {
    if (timer === undefined) return
    clearInterval(timer)
    timer = undefined
  }

  return { state, refresh, start, stop }
})
