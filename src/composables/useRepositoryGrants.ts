import { ref } from 'vue'
import { getActivePinia } from 'pinia'

import { worktreeError } from '@/composables/useWorktrees'
import { commands } from '@/api/ipcCommands'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { retryTransientRead } from '@/utils/ipcError'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

export function useRepositoryGrants() {
  const pinia = getActivePinia()
  const grants = ref<RepositoryGrantView[]>([])
  const unreadableCount = ref(0)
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
      const result = await retryTransientRead(() => commands.listRepositoryGrants())
      if (request !== generation) return
      if (result.status === 'error') {
        error.value = result.error
        return
      }
      grants.value = result.data.grants
      unreadableCount.value = result.data.unreadableCount
      if (pinia !== undefined) {
        const messages = useMessagesStore(pinia)
        for (const message of messages.items) {
          if (message.key.startsWith('repository-grants:unreadable:')) messages.dismiss(message.id)
        }
      }
      if (pinia !== undefined && result.data.unreadableCount > 0) useRepositoryStore(pinia).reportUnreadableRepositoryGrants(result.data.unreadableCount)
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
        if (pinia !== undefined) useRepositoryStore(pinia).reportRepositoryGrantRevocationFailure(identity, result.error.message)
        return false
      }
      if (!result.data) staleIdentity.value = identity
      await load()
      if (result.data && pinia !== undefined) useMessagesStore(pinia).dismissKey(`repository-grants:revoke:${identity}`)
      return result.data
    } catch (reason: unknown) {
      error.value = worktreeError(reason)
      if (pinia !== undefined) useRepositoryStore(pinia).reportRepositoryGrantRevocationFailure(identity, error.value.message)
      return false
    } finally {
      if (request === revocationSequence) revokingIdentity.value = null
    }
  }

  return { grants, unreadableCount, authorizing, loading, error, revokingIdentity, staleIdentity, load, revoke, authorize }
}
