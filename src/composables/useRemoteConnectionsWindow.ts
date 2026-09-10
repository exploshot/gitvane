import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted } from 'vue'

import { isRemoteRepositoryEvent, REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'

export function useRemoteConnectionsWindow(): void {
  const store = useRemoteConnectionsStore()
  let alive = true
  let unlisten: (() => void) | undefined

  onMounted(() => {
    if (!isTauri()) return
    void store.ensureWindowRegistered()
    void getCurrentWindow().listen<unknown>(REMOTE_EVENT_NAME, event => {
      if (!alive || !isRemoteRepositoryEvent(event.payload)) return
      store.applyEvent(event.payload)
    }).then(stop => {
      if (!alive) stop()
      else unlisten = stop
    }).catch(() => { store.connectError = REMOTE_CONNECT_COPY.notificationsUnavailable })
  })

  onBeforeUnmount(() => {
    alive = false
    unlisten?.()
    if (isTauri()) void store.closeWindow()
  })
}
