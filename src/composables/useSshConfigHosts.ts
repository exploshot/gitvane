import { onScopeDispose, ref } from 'vue'

import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTaskHandle } from '@/composables/useBackgroundTaskHandle'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { ipcErrorCode, retryTransientRead } from '@/utils/ipcError'
import type { SshConfigHost } from '@/types/generated/bindings'

export type SshConfigHostsState = 'idle' | 'loading' | 'loaded' | 'error'

export function useSshConfigHosts() {
  const state = ref<SshConfigHostsState>('idle')
  const hosts = ref<SshConfigHost[]>([])
  const error = ref<string | null>(null)
  const backgroundTask = useBackgroundTaskHandle()
  let generation = 0

  function reset(): void {
    generation += 1
    backgroundTask.abandon()
    state.value = 'idle'
    hosts.value = []
    error.value = null
    useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
      subject: REMOTE_CONNECT_COPY.hostsTask, identityKey: REMOTE_CONNECT_COPY.hostsIdentity })
  }

  async function load(): Promise<void> {
    const request = ++generation
    const currentTaskId = backgroundTask.begin({ phase: 'running', kind: 'component-progress',
      subject: REMOTE_CONNECT_COPY.hostsTask, identityKey: REMOTE_CONNECT_COPY.hostsIdentity })
    state.value = 'loading'
    error.value = null
    try {
      const result = await retryTransientRead(() => commands.listSshConfigHosts())
      if (request !== generation) return
      if (result.status === 'error') {
        hosts.value = []
        error.value = result.error.message
        state.value = 'error'
        backgroundTask.fail(currentTaskId, result.error.message,
          { available: () => state.value === 'error', run: () => { void load() } }, result.error.code)
        return
      }
      hosts.value = result.data.hosts
      state.value = 'loaded'
      backgroundTask.settle(currentTaskId)
    } catch (reason) {
      if (request !== generation) return
      hosts.value = []
      error.value = reason instanceof Error && reason.message.length > 0
        ? reason.message
        : REMOTE_CONNECT_COPY.hostsReadFailed
      state.value = 'error'
      backgroundTask.fail(currentTaskId, error.value,
        { available: () => state.value === 'error', run: () => { void load() } }, ipcErrorCode(reason))
    }
  }

  onScopeDispose(backgroundTask.abandon)

  return { state, hosts, error, load, reset }
}
