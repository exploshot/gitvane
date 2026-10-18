import { onBeforeUnmount, onMounted } from 'vue'

import { useProvidersStore } from '@/stores/providers'

export function useCredentialWarnings(): void {
  const providers = useProvidersStore()
  let active = true
  let unlisten: (() => void) | undefined

  onMounted(() => {
    void providers.subscribeCredentialWarnings(() => active).then(stop => {
      if (active) unlisten = stop
      else stop()
    })
  })

  onBeforeUnmount(() => {
    active = false
    unlisten?.()
  })
}
