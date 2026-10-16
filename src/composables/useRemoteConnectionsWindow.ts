import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted } from 'vue'

import { isCloneProgressFrame } from '@/composables/remoteCloneEvents'
import { isRemoteRepositoryEvent, REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_LISTENER_TASK_KEY, REMOTE_CLONE_PROGRESS_EVENT } from '@/constants/remoteClone'
import { REMOTE_CONNECT_COPY, REMOTE_REPOSITORY_LISTENER_TASK_KEY } from '@/constants/remoteConnect'
import { useRemoteWorkerOutput } from '@/composables/useRemoteWorkerOutput'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

// see NGG-285: the clone-progress listener shares this composable's window
// lifecycle (the connection's lifetime) rather than a job's or dialog's, so
// it is armed and torn down alongside the NGG-244 repository-event listener.
export function useRemoteConnectionsWindow(): void {
  useRemoteWorkerOutput()
  const store = useRemoteConnectionsStore()
  const clones = useRemoteCloneStore()
  let alive = true
  let unlisten: (() => void) | undefined
  let unlistenClone: (() => void) | undefined

  onMounted(() => {
    if (!isTauri()) return
    void store.ensureWindowRegistered()
    void getCurrentWindow().listen<unknown>(REMOTE_EVENT_NAME, event => {
      if (!alive || !isRemoteRepositoryEvent(event.payload)) return
      store.applyEvent(event.payload)
    }).then(stop => {
      if (!alive) stop()
      else {
        unlisten = stop
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: REMOTE_CONNECT_COPY.notificationsUnavailable, identityKey: REMOTE_REPOSITORY_LISTENER_TASK_KEY })
      }
    }).catch(() => { if (alive) store.reportListenerFailure() })
    void getCurrentWindow().listen<unknown>(REMOTE_CLONE_PROGRESS_EVENT, event => {
      if (!alive || !isCloneProgressFrame(event.payload)) return
      clones.applyProgressFrame(event.payload)
    }).then(stop => {
      if (!alive) stop()
      else {
        unlistenClone = stop
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: REMOTE_CLONE_COPY.progressListener, identityKey: REMOTE_CLONE_LISTENER_TASK_KEY })
      }
    }).catch(() => { if (alive) clones.reportListenerFailure() })
  })

  onBeforeUnmount(() => {
    alive = false
    unlisten?.()
    unlistenClone?.()
    if (isTauri()) void store.closeWindow()
  })
}
