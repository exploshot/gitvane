import { onMounted } from 'vue'

import { useProvidersStore } from '@/stores/providers'

let inFlight: Promise<void> | null = null

export function resetProviderAccountsBootstrap(): void {
  inFlight = null
}

export function bootstrapProviderAccounts(): Promise<void> {
  if (inFlight !== null) return inFlight
  const providers = useProvidersStore()
  if (providers.accountsLoaded) return Promise.resolve()
  const request = providers.loadAccounts().finally(() => {
    if (inFlight === request) inFlight = null
  })
  inFlight = request
  return request
}

export function useProviderAccountsBootstrap(): void {
  onMounted(() => {
    void bootstrapProviderAccounts()
  })
}
