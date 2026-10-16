import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted } from 'vue'

import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'

const CREDENTIAL_WARNING_EVENT = 'git-credential-warning'
const CREDENTIAL_WARNING_TOAST = 'git-credential-warning'
const CREDENTIAL_WARNING_LISTENER_TOAST = 'git-credential-warning:listener'
const CREDENTIAL_WARNING_UNAVAILABLE = 'Git credential helper warnings are unavailable.'

export function useCredentialWarnings(): void {
  const toasts = useToastStore()
  let active = true
  let unlisten: (() => void) | undefined

  onMounted(() => {
    if (!isTauri()) return
    void getCurrentWindow().listen<unknown>(CREDENTIAL_WARNING_EVENT, event => {
      if (!active || typeof event.payload !== 'string' || event.payload.length === 0) return
      toasts.show({ key: CREDENTIAL_WARNING_TOAST, kind: 'warning', message: event.payload })
    }).then(stop => {
      if (active) {
        unlisten = stop
        useMessagesStore().dismissKey(CREDENTIAL_WARNING_LISTENER_TOAST)
      }
      else stop()
    }).catch(() => {
      if (active) toasts.show({ key: CREDENTIAL_WARNING_LISTENER_TOAST, kind: 'warning', message: CREDENTIAL_WARNING_UNAVAILABLE })
    })
  })

  onBeforeUnmount(() => {
    active = false
    unlisten?.()
  })
}
