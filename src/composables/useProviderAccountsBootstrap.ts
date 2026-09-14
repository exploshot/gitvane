import { onMounted } from 'vue'

import { useProvidersStore } from '@/stores/providers'

let inFlight: Promise<void> | null = null

export function resetProviderAccountsBootstrap(): void {
  inFlight = null
}

export function bootstrapProviderAccounts(): Promise<void> {
  if (inFlight !== null) return inFlight
  const providers = useProvidersStore()
  inFlight = providers.loadAccounts()
  return inFlight
}

export function useProviderAccountsBootstrap(): void {
  onMounted(() => {
    void bootstrapProviderAccounts()
  })
}
