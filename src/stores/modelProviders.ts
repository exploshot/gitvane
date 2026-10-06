import { defineStore } from 'pinia'
import { MODEL_PROVIDER_COPY } from '@/constants/settings'
import { commands } from '@/types/generated/bindings'
import type { ModelProviderSnapshot } from '@/types/generated/bindings'

interface ModelProvidersState {
  snapshot: ModelProviderSnapshot | null
  loading: boolean
  error: string | null
}

export const useModelProvidersStore = defineStore('modelProviders', {
  state: (): ModelProvidersState => ({ snapshot: null, loading: false, error: null }),
  actions: {
    async load(): Promise<boolean> {
      this.loading = true
      try {
        const result = await commands.getModelProviderSnapshot()
        if (result.status === 'error') {
          this.snapshot = null
          this.error = MODEL_PROVIDER_COPY.loadFailed
          return false
        }
        this.snapshot = result.data
        this.error = null
        return true
      } catch {
        this.snapshot = null
        this.error = MODEL_PROVIDER_COPY.loadFailed
        return false
      } finally {
        this.loading = false
      }
    },
  },
})
