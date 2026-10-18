import { getCurrentScope, onScopeDispose, ref } from 'vue'
import { useRepositoryStore } from '@/stores/repository'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

export function useRepositoryGrants() {
  const repository = useRepositoryStore()
  const grants = ref<RepositoryGrantView[]>([])
  const unreadableCount = ref(0)
  const authorizing = ref(false)
  const loading = ref(false)
  const error = ref<IpcError | null>(null)
  const revokingIdentity = ref<string | null>(null)
  const staleIdentity = ref<string | null>(null)
  let generation = 0
  let revocationSequence = 0
  let disposed = false
  if (getCurrentScope() !== undefined) onScopeDispose(() => { disposed = true; generation += 1; revocationSequence += 1 })

  async function load(): Promise<void> {
    if (disposed) return
    const request = ++generation
    loading.value = true
    error.value = null
    try {
      const result = await repository.readRepositoryGrants(() => !disposed && request === generation, load)
      if (request !== generation) return
      if (result.status === 'error') {
        error.value = result.error
        return
      }
      grants.value = result.data.grants
      unreadableCount.value = result.data.unreadableCount
    } finally {
      if (request === generation) loading.value = false
    }
  }

  async function authorize(): Promise<void> {
    if (authorizing.value) return
    authorizing.value = true
    error.value = null
    try {
      const result = await repository.authorizeRepositoryGrant(() => !disposed)
      if (disposed) return
      if (result.status === 'error') { error.value = result.error; return }
      if (result.data !== null) await load()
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
      const result = await repository.revokeRepositoryGrant(identity, () => !disposed && request === revocationSequence)
      if (disposed) return false
      if (result.status === 'error') {
        error.value = result.error
        return false
      }
      if (!result.data) staleIdentity.value = identity
      await load()
      return result.data
    } finally {
      if (request === revocationSequence) revokingIdentity.value = null
    }
  }

  return { grants, unreadableCount, authorizing, loading, error, revokingIdentity, staleIdentity, load, revoke, authorize }
}
