import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted } from 'vue'

import { isLocalCloneProgressEvent } from '@/composables/remoteCloneEvents'
import { LOCAL_CLONE_PROGRESS_EVENT } from '@/constants/remoteClone'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_LISTENER_TASK_KEY } from '@/constants/localClone'
import { useLocalCloneStore } from '@/stores/localClone'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

// see NGG-335/NGG-346: local_clone.rs has no session/window-registration
// step, so this listener's lifecycle is the mounted component's, unlike
// useRemoteConnectionsWindow's connection-scoped clone listener.
export function useLocalCloneWindow(): void {
  const clones = useLocalCloneStore()
  let alive = true
  let unlisten: (() => void) | undefined

  onMounted(() => {
    if (!isTauri()) return
    void getCurrentWindow().listen<unknown>(LOCAL_CLONE_PROGRESS_EVENT, event => {
      if (!alive || !isLocalCloneProgressEvent(event.payload)) return
      clones.applyProgressEvent(event.payload)
    }).then(stop => {
      if (!alive) stop()
      else {
        unlisten = stop
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: LOCAL_CLONE_COPY.progressListener, identityKey: LOCAL_CLONE_LISTENER_TASK_KEY })
      }
    }).catch(() => {
      if (alive) clones.reportListenerFailure()
    })
  })

  onBeforeUnmount(() => {
    alive = false
    unlisten?.()
  })
}
