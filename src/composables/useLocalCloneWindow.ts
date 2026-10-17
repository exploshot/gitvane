import { onBeforeUnmount, onMounted } from 'vue'

import { useLocalCloneStore } from '@/stores/localClone'

// see NGG-335/NGG-346: local_clone.rs has no session/window-registration
// step, so this listener's lifecycle is the mounted component's, unlike
// useRemoteConnectionsWindow's connection-scoped clone listener.
export function useLocalCloneWindow(): void {
  const clones = useLocalCloneStore()
  let alive = true
  let unlisten: (() => void) | undefined

  onMounted(() => {
    void clones.subscribeProgress(() => alive).then(stop => {
      if (!alive) stop()
      else unlisten = stop
    })
  })

  onBeforeUnmount(() => {
    alive = false
    unlisten?.()
  })
}
