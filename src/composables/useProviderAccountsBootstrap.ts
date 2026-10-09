import { onMounted } from 'vue'

import { useProvidersStore } from '@/stores/providers'

let inFlight: Promise<void> | null = null
let refreshAfterFlight: Promise<void> | null = null
let attempted = false

export function resetProviderAccountsBootstrap(): void {
  inFlight = null
  refreshAfterFlight = null
  attempted = false
}

export function bootstrapProviderAccounts(refresh = false): Promise<void> {
  if (inFlight !== null) {
    if (!refresh) return inFlight
    if (refreshAfterFlight !== null) return refreshAfterFlight
    const followUp = inFlight.then(() => {
      if (refreshAfterFlight === followUp) refreshAfterFlight = null
      return bootstrapProviderAccounts(true)
    }).finally(() => {
      if (refreshAfterFlight === followUp) refreshAfterFlight = null
    })
    refreshAfterFlight = followUp
    return followUp
  }
  const providers = useProvidersStore()
  if (!refresh && (attempted || providers.accountsLoaded)) {
    attempted = true
    return Promise.resolve()
  }
  attempted = true
  const request = providers.loadAccounts().finally(() => {
    if (inFlight === request) {
      inFlight = null
    }
  })
  inFlight = request
  return request
}

export function useProviderAccountsBootstrap(): void {
  onMounted(() => {
    void bootstrapProviderAccounts()
  })
}
