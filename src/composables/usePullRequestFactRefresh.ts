import { isTauri } from '@tauri-apps/api/core'
import { onBeforeUnmount, onMounted } from 'vue'

import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'

export { PR_FACT_REFRESH_EVENT, isPrFactRefreshEvent } from '@/api/pullRequestInbox'
export type { PrFactRefreshEvent } from '@/api/pullRequestInbox'

export function usePullRequestFactRefresh(): Promise<void> {
  const inbox = usePullRequestInboxStore()
  let alive = true
  let unlisten: (() => void) | undefined
  let listenerReady!: () => void
  const ready = new Promise<void>(resolve => { listenerReady = resolve })

  onMounted(() => {
    if (!isTauri()) { listenerReady(); return }
    void inbox.listenForFactRefresh(() => alive).then(stop => {
      if (!alive) { stop(); listenerReady(); return }
      unlisten = stop
      listenerReady()
    })
  })

  onBeforeUnmount(() => { alive = false; unlisten?.() })
  return ready
}
