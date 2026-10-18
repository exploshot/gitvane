import { onScopeDispose, ref } from 'vue'

import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { useBackgroundTaskHandle } from '@/composables/useBackgroundTaskHandle'
import { retryAlways } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useRemoteDiscoveryOperationsStore } from '@/stores/remoteDiscoveryOperations'
import { isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import type { SshConfigHost } from '@/types/generated/bindings'

export type SshConfigHostsState = 'idle' | 'loading' | 'loaded' | 'error'

export function useSshConfigHosts(recover?: () => Promise<void>) {
  const state = ref<SshConfigHostsState>('idle')
  const hosts = ref<SshConfigHost[]>([])
  const error = ref<string | null>(null)
  const backgroundTask = useBackgroundTaskHandle()
  const operations = useRemoteDiscoveryOperationsStore()
  let generation = 0
  let disposed = false

  function retry(): Promise<void> {
    return recover === undefined ? load() : recover()
  }

  function failLoad(taskId: BackgroundTaskId, message: string, code?: string): void {
    if (isNonFailureOperation({ code }) || isTransientBusy({ code })) {
      backgroundTask.abandon(taskId)
      return
    }
    backgroundTask.fail(taskId, message, retryAlways(() => { void retry() }), code)
  }

  function reset(): void {
    generation += 1
    backgroundTask.abandon()
    state.value = 'idle'
    hosts.value = []
    error.value = null
  }

  async function load(): Promise<void> {
    const request = ++generation
    const currentTaskId = backgroundTask.begin({ phase: 'running', kind: 'component-progress',
      subject: REMOTE_CONNECT_COPY.hostsTask, identityKey: REMOTE_CONNECT_COPY.hostsIdentity })
    state.value = 'loading'
    error.value = null
    const result = await operations.listHosts(() => request === generation, retry, () => !disposed)
    if (request !== generation) return
    if (result.status === 'error') {
      hosts.value = []
      error.value = result.error.message
      state.value = 'error'
      failLoad(currentTaskId, result.error.message, result.error.code)
      return
    }
    hosts.value = result.data.hosts
    state.value = 'loaded'
    backgroundTask.settle(currentTaskId)
  }

  onScopeDispose(() => { disposed = true; generation += 1; backgroundTask.abandon() })

  return { state, hosts, error, load, reset }
}
