import { onMounted } from 'vue'

import { useProvidersStore } from '@/stores/providers'

let inFlight: Promise<void> | null = null
let inFlightPath: string | null = null
let loadedPath: string | null = null
let observedPath: string | null = null

export function observeProviderCheckout(repoPath: string): void {
  if (observedPath === repoPath) return
  observedPath = repoPath
  loadedPath = null
}

export function resetProviderAccountsBootstrap(): void {
  inFlight = null
  inFlightPath = null
  loadedPath = null
  observedPath = null
}

export function bootstrapProviderAccounts(repoPath?: string): Promise<void> {
  if (inFlight !== null && (repoPath === undefined || repoPath === inFlightPath)) return inFlight
  const providers = useProvidersStore()
  if (providers.accountsLoaded && (repoPath === undefined || repoPath === loadedPath)) return Promise.resolve()
  const request = providers.loadAccounts().finally(() => {
    if (inFlight === request) {
      if (providers.accountsLoaded && repoPath !== undefined && observedPath === repoPath) loadedPath = repoPath
      inFlight = null
      inFlightPath = null
    }
  })
  inFlight = request
  inFlightPath = repoPath ?? null
  return request
}

export function useProviderAccountsBootstrap(): void {
  onMounted(() => {
    void bootstrapProviderAccounts()
  })
}
