import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, watch } from 'vue'

import { isPrInboxChangedEvent, pollPullRequestInbox } from '@/api/pullRequestInbox'
import { PR_INBOX_CHANGED_EVENT, PR_INBOX_COPY, PR_INBOX_POLL } from '@/constants/pullRequestInbox'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'

function pollDelayMs(nextPollAfterSeconds: number): number {
  return Math.max(nextPollAfterSeconds * PR_INBOX_POLL.millisecondsPerSecond, PR_INBOX_POLL.floorMs)
}

// see NGG-336: one poll at a time across mounts; the store's nextPollAt
// carries the backend interval so remounts and resumes never poll early.
export function usePullRequestInboxAutoRefresh(): void {
  const store = usePullRequestInboxStore()
  let alive = false
  let listening = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let unlisten: (() => void) | undefined

  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function schedule(): void {
    clearTimer()
    if (!alive || !visible() || store.polling) return
    timer = setTimeout(() => { void poll() }, Math.max(store.nextPollAt - Date.now(), PR_INBOX_POLL.minimumDelayMs))
  }

  async function poll(): Promise<void> {
    timer = undefined
    if (!alive || !visible() || store.polling) return
    store.polling = true
    const startedAt = Date.now()
    let delayMs: number = PR_INBOX_POLL.backoffMs
    try {
      const outcome = await pollPullRequestInbox()
      delayMs = pollDelayMs(outcome.nextPollAfterSeconds)
      if (alive && !(outcome.changed && listening)) await store.load()
    } catch {
      if (alive) store.error = PR_INBOX_COPY.pollFailed
    } finally {
      store.nextPollAt = startedAt + delayMs
      store.polling = false
    }
  }

  watch(() => [store.polling, store.nextPollAt], schedule, { flush: 'sync' })

  function onVisibility(): void {
    if (visible()) schedule()
    else clearTimer()
  }

  onMounted(() => {
    alive = true
    if (isTauri()) {
      void listen<unknown>(PR_INBOX_CHANGED_EVENT, (event) => {
        if (!alive) return
        if (!isPrInboxChangedEvent(event.payload)) { store.error = PR_INBOX_COPY.invalidPayload; return }
        void store.load()
      }).then((stop) => {
        if (!alive) { stop(); return }
        unlisten = stop
        listening = true
      }).catch(() => {
        if (alive) store.error = PR_INBOX_COPY.eventsUnavailable
      })
    }
    document.addEventListener('visibilitychange', onVisibility)
    schedule()
  })

  onBeforeUnmount(() => {
    alive = false
    clearTimer()
    unlisten?.()
    document.removeEventListener('visibilitychange', onVisibility)
  })
}
