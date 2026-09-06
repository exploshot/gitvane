import { onScopeDispose, ref } from 'vue'

import { REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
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
  let request = 0

  function reset(): void {
    request += 1
    name.value = ''; email.value = ''; editing.value = false
    loading.value = false; missing.value = false; error.value = null
  }
  async function load(): Promise<void> {
    reset()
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
      if (result.status === 'error') { error.value = result.error.message; editing.value = true; return }
      if (result.data === null) { missing.value = true; editing.value = true; return }
      if (!isIdentity(result.data)) { error.value = copy.invalid; editing.value = true; return }
      name.value = result.data.name; email.value = result.data.email
    } catch (reason: unknown) {
      if (current()) { error.value = reason instanceof Error ? reason.message : copy.identityFailed; editing.value = true }
    } finally { if (current()) loading.value = false }
  }
  onScopeDispose(reset)
  return { name, email, editing, loading, missing, error, load, reset }
}
