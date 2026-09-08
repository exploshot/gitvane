import { ref } from 'vue'

import { worktreeError } from '@/composables/useWorktrees'
import { commands } from '@/types/generated/bindings'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

export function useRepositoryGrants() {
  const grants = ref<RepositoryGrantView[]>([])
  const loading = ref(false)
  const error = ref<IpcError | null>(null)
  const revokingIdentity = ref<string | null>(null)
  const staleIdentity = ref<string | null>(null)
  let generation = 0

  async function load(): Promise<void> {
    const request = ++generation
    loading.value = true
    error.value = null
    try {
      const result = await commands.listRepositoryGrants()
      if (request !== generation) return
      if (result.status === 'error') {
        error.value = result.error
        return
      }
      grants.value = result.data
    } catch (reason: unknown) {
      if (request !== generation) return
      error.value = worktreeError(reason)
    } finally {
      if (request === generation) loading.value = false
    }
  }

  async function revoke(identity: string): Promise<boolean> {
    revokingIdentity.value = identity
    staleIdentity.value = null
    error.value = null
    try {
      const result = await commands.revokeRepositoryGrant(identity)
      if (result.status === 'error') {
        error.value = result.error
        return false
      }
      if (!result.data) staleIdentity.value = identity
      await load()
      return result.data
    } catch (reason: unknown) {
      error.value = worktreeError(reason)
      return false
    } finally {
      revokingIdentity.value = null
    }
  }

  return { grants, loading, error, revokingIdentity, staleIdentity, load, revoke }
}
