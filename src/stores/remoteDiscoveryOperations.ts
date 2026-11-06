import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { REMOTE_CONNECT_COPY, REMOTE_CONNECT_MESSAGE_PREFIX } from '@/constants/remoteConnect'
import { useMessagesStore } from '@/stores/messages'
import type { RemoteDirectoryRequest } from '@/types/generated/bindings'
import { isNonFailureOperation, isTransientBusy, retryTransientRead, toIpcError } from '@/utils/ipcError'

function directoryMessageKey(request: RemoteDirectoryRequest): string {
  return JSON.stringify([REMOTE_CONNECT_MESSAGE_PREFIX, request.host, request.user, request.port, request.path])
}

export const useRemoteDiscoveryOperationsStore = defineStore('remoteDiscoveryOperations', () => {
  const messages = useMessagesStore()

  async function listHosts(current: () => boolean, retry: () => Promise<void>, retryAvailable: () => boolean) {
    let result: Awaited<ReturnType<typeof commands.listSshConfigHosts>>
    try {
      result = await retryTransientRead(() => commands.listSshConfigHosts())
    } catch (reason) {
      const error = toIpcError(reason, REMOTE_CONNECT_COPY.hostsReadFailed)
      result = { status: 'error', error: error.message.length > 0 ? error
        : { ...error, message: REMOTE_CONNECT_COPY.hostsReadFailed } }
    }
    if (!current()) return result
    const key = `${REMOTE_CONNECT_MESSAGE_PREFIX}${REMOTE_CONNECT_COPY.hostsIdentity}`
    if (result.status === 'error') {
      if (!isNonFailureOperation(result.error) && !isTransientBusy(result.error)) messages.add({ key,
        identity: { kind: 'remote-connect', subject: REMOTE_CONNECT_COPY.hostsIdentity },
        failure: { kind: 'remote-connect', code: result.error.code }, severity: 'error',
        source: REMOTE_CONNECT_COPY.hostsTask, text: result.error.message,
        action: { label: REMOTE_CONNECT_COPY.retry, identity: key, disabled: () => !retryAvailable(),
          run: async () => { if (retryAvailable()) await retry() } } })
    } else messages.dismissKey(key)
    return result
  }

  async function listDirectory(request: RemoteDirectoryRequest, current: () => boolean) {
    let result: Awaited<ReturnType<typeof commands.listRemoteDirectory>>
    try {
      result = await retryTransientRead(() => commands.listRemoteDirectory(request))
    } catch (reason) {
      result = { status: 'error', error: toIpcError(reason, REMOTE_CONNECT_COPY.pickerFailureFallback) }
    }
    if (!current()) return result
    const identity = directoryMessageKey(request)
    if (result.status === 'error') {
      if (!isNonFailureOperation(result.error) && !isTransientBusy(result.error)) messages.add({ key: identity,
        identity: { kind: 'remote-connect', subject: identity },
        failure: { kind: 'remote-connect', code: result.error.code },
        severity: 'error', source: REMOTE_CONNECT_COPY.pickerTask, text: result.error.message })
    } else if (result.data.truncated) {
      messages.add({ key: identity,
        identity: { kind: 'remote-connect', subject: identity },
        severity: 'warning', source: REMOTE_CONNECT_COPY.pickerTask, text: REMOTE_CONNECT_COPY.pickerTruncated })
    }
    return result
  }

  function dismissDirectoryMessage(request: RemoteDirectoryRequest): void {
    messages.dismissKey(directoryMessageKey(request))
  }

  return { listHosts, listDirectory, dismissDirectoryMessage }
})
