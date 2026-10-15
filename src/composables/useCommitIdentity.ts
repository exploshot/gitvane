import { onScopeDispose, ref, watch } from 'vue'

import { errorMessage, ipcErrorCode, isJobSuperseded } from '@/utils/ipcError'
import { REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/api/ipcCommands'
import type { CommitIdentity } from '@/types/generated/bindings'

function isIdentity(value: unknown): value is CommitIdentity {
  if (typeof value !== 'object' || value === null) return false
  const identity = value as Record<string, unknown>
  return typeof identity.name === 'string' && identity.name.trim().length > 0
    && typeof identity.email === 'string' && identity.email.trim().length > 0
}

export function useCommitIdentity() {
  const repository = useRepositoryStore()
  const name = ref('')
  const email = ref('')
  const editing = ref(false)
  const loading = ref(false)
  const missing = ref(false)
  const error = ref<string | null>(null)
  const errorCode = ref<string | null>(null)
  const cancelled = ref(false)
  const overridden = ref(false)
  let request = 0

  function reset(): void {
    request += 1
    name.value = ''; email.value = ''; editing.value = false
    loading.value = false; missing.value = false; error.value = null; errorCode.value = null; cancelled.value = false
    overridden.value = false
  }
  // see NGG-136: a deliberate author edit outranks the configured default,
  // including an emptied field, which stays an invalid draft.
  function applyOverride(nextName: string, nextEmail: string): void {
    name.value = nextName; email.value = nextEmail
    editing.value = true; overridden.value = true
  }
  function markOverride(): boolean {
    if (!editing.value || loading.value) return false
    overridden.value = true
    return true
  }
  function clearOverride(): void { overridden.value = false }
  async function load(): Promise<void> {
    const override = overridden.value ? { name: name.value, email: email.value } : null
    reset()
    if (override !== null) applyOverride(override.name, override.email)
    const path = repository.repoPath
    if (path === null) return
    const currentRequest = request
    const owner = repository.activeTabId
    const epoch = repository.activeTabEpoch
    const generation = repository.loadGeneration
    const current = () => currentRequest === request && repository.repoPath === path
      && repository.activeTabId === owner && repository.activeTabEpoch === epoch
      && repository.loadGeneration === generation
    loading.value = true
    try {
      const result = await commands.getCommitIdentity(path)
      if (!current()) return
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { cancelled.value = true; return }
        error.value = result.error.message; errorCode.value = result.error.code; editing.value = true; return
      }
      if (result.data === null) { missing.value = true; editing.value = true; return }
      if (!isIdentity(result.data)) { error.value = copy.invalid; editing.value = true; return }
      if (overridden.value) return
      name.value = result.data.name; email.value = result.data.email
    } catch (reason: unknown) {
      if (current()) {
        if (isJobSuperseded(reason)) cancelled.value = true
        else { error.value = errorMessage(reason, copy.identityFailed); errorCode.value = ipcErrorCode(reason) ?? null; editing.value = true }
      }
    } finally { if (current()) loading.value = false }
  }
  async function settle(): Promise<void> {
    while (loading.value) {
      await new Promise<void>(resolve => {
        const stop = watch(loading, value => {
          if (!value) { stop(); resolve() }
        }, { flush: 'post' })
      })
    }
  }
  onScopeDispose(reset)
  return { name, email, editing, loading, missing, error, errorCode, cancelled, overridden, load, settle, reset, applyOverride, markOverride, clearOverride }
}
