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

export function bootstrapProviderAccounts(providersOrRefresh: ReturnType<typeof useProvidersStore> | boolean = false, refresh = false): Promise<void> {
  const providers = typeof providersOrRefresh === 'boolean' ? useProvidersStore() : providersOrRefresh
  const shouldRefresh = typeof providersOrRefresh === 'boolean' ? providersOrRefresh : refresh
  if (inFlight !== null) {
    if (!shouldRefresh) return inFlight
    if (refreshAfterFlight !== null) return refreshAfterFlight
    const followUp = inFlight.then(() => {
      if (refreshAfterFlight === followUp) refreshAfterFlight = null
      return bootstrapProviderAccounts(providers, true)
    }).finally(() => {
      if (refreshAfterFlight === followUp) refreshAfterFlight = null
    })
    refreshAfterFlight = followUp
    return followUp
  }
  if (!shouldRefresh && (attempted || providers.accountsLoaded)) {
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
