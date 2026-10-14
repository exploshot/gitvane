import { ref } from 'vue'

import { worktreeError } from '@/composables/useWorktrees'
import { commands } from '@/api/ipcCommands'
import { useRepositoryStore } from '@/stores/repository'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

export function useRepositoryGrants() {
  const grants = ref<RepositoryGrantView[]>([])
  const authorizing = ref(false)
  const loading = ref(false)
  const error = ref<IpcError | null>(null)
  const revokingIdentity = ref<string | null>(null)
  const staleIdentity = ref<string | null>(null)
  let generation = 0
  let revocationSequence = 0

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
      grants.value = result.data.grants
      if (result.data.unreadableCount > 0) useRepositoryStore().reportUnreadableRepositoryGrants(result.data.unreadableCount)
    } catch (reason: unknown) {
      if (request !== generation) return
      error.value = worktreeError(reason)
    } finally {
      if (request === generation) loading.value = false
    }
  }

  async function authorize(): Promise<void> {
    if (authorizing.value) return
    authorizing.value = true
    error.value = null
    try {
      const result = await commands.openRepository()
      if (result.status === 'error') { error.value = result.error; return }
      if (result.data !== null) await load()
    } catch (reason: unknown) {
      error.value = worktreeError(reason)
    } finally {
      authorizing.value = false
    }
  }

  async function revoke(identity: string): Promise<boolean> {
    if (revokingIdentity.value !== null) return false
    const request = ++revocationSequence
    revokingIdentity.value = identity
    staleIdentity.value = null
    error.value = null
    try {
      const result = await commands.revokeRepositoryGrant(identity)
      if (result.status === 'error') {
        error.value = result.error
        useRepositoryStore().reportRepositoryGrantRevocationFailure(identity, result.error.message)
        return false
      }
      if (!result.data) staleIdentity.value = identity
      await load()
      return result.data
    } catch (reason: unknown) {
      error.value = worktreeError(reason)
      useRepositoryStore().reportRepositoryGrantRevocationFailure(identity, error.value.message)
      return false
    } finally {
      if (request === revocationSequence) revokingIdentity.value = null
    }
  }

  return { grants, authorizing, loading, error, revokingIdentity, staleIdentity, load, revoke, authorize }
}
