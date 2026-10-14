import { onScopeDispose, ref } from 'vue'

import { REMOTE_CONNECT_COPY, REMOTE_CONNECT_SCHEMA_VERSION } from '@/constants/remoteConnect'
import { commands } from '@/api/ipcCommands'
import type { IpcErrorCode, RemoteDirectoryListing, RemoteDirectoryRequest } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useBackgroundTaskHandle } from '@/composables/useBackgroundTaskHandle'

export interface RemoteHostCoordinates {
  host: string
  user: string | null
  port: number
}

export type RemoteDirectoryBrowserState = 'idle' | 'loading' | 'loaded' | 'error'

export const REMOTE_DIRECTORY_CACHE_LIMIT = 64

function cacheKey(coordinates: RemoteHostCoordinates, path: string): string {
  return `${coordinates.host}\u0000${coordinates.user ?? ''}\u0000${coordinates.port}\u0000${path}`
}

export function useRemoteDirectoryBrowser() {
  const state = ref<RemoteDirectoryBrowserState>('idle')
  const listing = ref<RemoteDirectoryListing | null>(null)
  const errorMessage = ref<string | null>(null)
  const errorCode = ref<IpcErrorCode | null>(null)
  const backgroundTasks = useBackgroundTasksStore()
  const backgroundTask = useBackgroundTaskHandle()

  const cache = new Map<string, RemoteDirectoryListing>()
  let requestSequence = 0
  function cacheListing(key: string, value: RemoteDirectoryListing): void {
    cache.delete(key)
    cache.set(key, value)
    if (cache.size > REMOTE_DIRECTORY_CACHE_LIMIT) {
      const oldestKey = cache.keys().next().value
      if (oldestKey !== undefined) cache.delete(oldestKey)
    }
  }

  function reset(): void {
    requestSequence += 1
    backgroundTask.abandon()
    listing.value = null
    state.value = 'idle'
    errorMessage.value = null
    errorCode.value = null
  }

  async function list(
    coordinates: RemoteHostCoordinates,
    path: string,
    options: { forceRefresh?: boolean } = {},
  ): Promise<void> {
    const sequence = ++requestSequence
    backgroundTask.abandon()
    const key = cacheKey(coordinates, path)
    const cached = cache.get(key)
    if (cached !== undefined && options.forceRefresh !== true) {
      cache.delete(key)
      cache.set(key, cached)
      listing.value = cached
      state.value = 'loaded'
      errorMessage.value = null
      errorCode.value = null
      return
    }
    listing.value = null
    state.value = 'loading'
    errorMessage.value = null
    errorCode.value = null
    const request: RemoteDirectoryRequest = {
      schemaVersion: REMOTE_CONNECT_SCHEMA_VERSION,
      host: coordinates.host,
      user: coordinates.user,
      port: coordinates.port,
      path,
    }
    const currentTaskId = backgroundTask.begin({ phase: 'running', kind: 'component-progress',
      subject: REMOTE_CONNECT_COPY.pickerTask, identityKey: key })
    let result: Awaited<ReturnType<typeof commands.listRemoteDirectory>>
    try {
      result = await commands.listRemoteDirectory(request)
    } catch (reason) {
      if (sequence !== requestSequence) return
      const failure = toIpcError(reason, REMOTE_CONNECT_COPY.pickerFailureFallback)
      state.value = 'error'
      errorMessage.value = failure.message
      errorCode.value = failure.code
      backgroundTask.fail(currentTaskId, failure.message, null)
      return
    }
    if (sequence !== requestSequence) return
    if (result.status === 'error') {
      state.value = 'error'
      errorMessage.value = result.error.message
      errorCode.value = result.error.code
      backgroundTask.fail(currentTaskId, result.error.message, null)
      return
    }
    cacheListing(key, result.data)
    cacheListing(cacheKey(coordinates, result.data.path), result.data)
    listing.value = result.data
    state.value = 'loaded'
    backgroundTask.settle(currentTaskId)
    if (result.data.truncated) backgroundTasks.warn({ kind: 'component-progress',
      subject: REMOTE_CONNECT_COPY.pickerFailureFallback, identityKey: key }, REMOTE_CONNECT_COPY.pickerTruncated)
  }

  onScopeDispose(backgroundTask.abandon)

  return { state, listing, errorMessage, errorCode, list, reset }
}
