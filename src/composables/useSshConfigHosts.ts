import { onScopeDispose, ref } from 'vue'

import { REMOTE_CONNECT_COPY, REMOTE_CONNECT_MESSAGE_PREFIX } from '@/constants/remoteConnect'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTaskHandle } from '@/composables/useBackgroundTaskHandle'
import { retryAlways } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { ipcErrorCode, isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import type { SshConfigHost } from '@/types/generated/bindings'

export type SshConfigHostsState = 'idle' | 'loading' | 'loaded' | 'error'

export function useSshConfigHosts(recover?: () => Promise<void>) {
  const state = ref<SshConfigHostsState>('idle')
  const hosts = ref<SshConfigHost[]>([])
  const error = ref<string | null>(null)
  const backgroundTask = useBackgroundTaskHandle()
  const messages = useMessagesStore()
  const messageKey = `${REMOTE_CONNECT_MESSAGE_PREFIX}${REMOTE_CONNECT_COPY.hostsIdentity}`
  let generation = 0

  function retry(): Promise<void> {
    return recover === undefined ? load() : recover()
  }

  function failLoad(taskId: BackgroundTaskId, message: string, code?: string): void {
    if (isNonFailureOperation({ code }) || isTransientBusy({ code })) {
      backgroundTask.abandon(taskId)
      return
    }
    backgroundTask.fail(taskId, message, retryAlways(() => { void retry() }), code, false)
    messages.add({ key: messageKey,
      identity: { kind: 'remote-connect', subject: REMOTE_CONNECT_COPY.hostsIdentity },
      failure: { kind: 'remote-connect', code }, severity: 'error',
      source: REMOTE_CONNECT_COPY.hostsTask, text: message,
      action: { label: REMOTE_CONNECT_COPY.retry, run: retry } })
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
    try {
      const result = await retryTransientRead(() => commands.listSshConfigHosts())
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
      messages.dismissKey(messageKey)
    } catch (reason) {
      if (request !== generation) return
      hosts.value = []
      error.value = reason instanceof Error && reason.message.length > 0
        ? reason.message
        : REMOTE_CONNECT_COPY.hostsReadFailed
      state.value = 'error'
      failLoad(currentTaskId, error.value, ipcErrorCode(reason))
    }
  }

  onScopeDispose(backgroundTask.abandon)

  return { state, hosts, error, load, reset }
}
