import { ref } from 'vue'

import { worktreeError } from '@/composables/useWorktrees'
import { REMOTE_CONSENT_COPY as copy, remoteConsentPrepareErrorMessage, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useMessagesStore } from '@/stores/messages'
import { retryTransientRead } from '@/utils/ipcError'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import type {
  IpcError, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
} from '@/types/generated/bindings'

export function useRemoteDeploymentConsent() {
  let prepareGeneration = 0
  let activeTargetKey: string | null = null
  let activePrepareTask: BackgroundTaskId | null = null
  const preparing = ref(false)
  const request = ref<RemoteDeploymentConsentRequest | null>(null)
  const prepareError = ref<IpcError | null>(null)

  const granting = ref(false)

  const grants = ref<RemoteDeploymentConsentGrant[]>([])
  const listing = ref(false)
  const listError = ref<IpcError | null>(null)

  const revokingKey = ref<string | null>(null)
  const staleKey = ref<string | null>(null)

  function targetKey(target: RemoteDeploymentTarget): string {
    return JSON.stringify([target.schemaVersion, remoteDeploymentConsentKey(target)])
  }

  function invalidatePrepare(): void {
    prepareGeneration += 1
    activeTargetKey = null
    preparing.value = false
    prepareError.value = null
    request.value = null
    if (activePrepareTask !== null) useBackgroundTasksStore().abandon(activePrepareTask)
    activePrepareTask = null
  }

  function matchesRequest(target: RemoteDeploymentTarget | null): boolean {
    return target !== null && request.value !== null && activeTargetKey === targetKey(target)
  }

  async function prepare(target: RemoteDeploymentTarget, contained = false): Promise<RemoteDeploymentConsentRequest | null> {
    if (activePrepareTask !== null) useBackgroundTasksStore().abandon(activePrepareTask)
    const generation = ++prepareGeneration
    const key = targetKey(target)
    activeTargetKey = key
    preparing.value = true
    prepareError.value = null
    request.value = null
    const taskId = useBackgroundTasksStore().begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
      kind: 'component-progress', subject: copy.title, detail: copy.preparingJob,
      identityKey: remoteDeploymentConsentKey(target) })
    activePrepareTask = taskId
    try {
      const result = contained
        ? await retryTransientRead(() => commands.prepareRemoteWorkerConsent(target))
        : await retryTransientRead(() => commands.prepareRemoteDeploymentConsent(target))
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      if (result.status === 'error') {
        prepareError.value = result.error
        fail(taskId, 'prepare', remoteDeploymentConsentKey(target), result.error,
          `${copy.prepareFailedPrefix}${remoteConsentPrepareErrorMessage(result.error)}`,
          () => { void prepare(target, contained) }, key)
        return null
      }
      request.value = result.data
      if (result.data.resourceBundleStatus === 'failedVerification') {
        useRemoteWorkersStore().reportConsentBundleFailure(remoteDeploymentConsentKey(target))
      }
      else useMessagesStore().dismissKey(`remote-consent:bundle:${remoteDeploymentConsentKey(target)}`)
      useBackgroundTasksStore().settle(taskId)
      return result.data
    } catch (reason: unknown) {
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      const error = worktreeError(reason)
      prepareError.value = error
      fail(taskId, 'prepare', remoteDeploymentConsentKey(target), error,
        `${copy.prepareFailedPrefix}${remoteConsentPrepareErrorMessage(error)}`,
        () => { void prepare(target, contained) }, key)
      return null
    } finally {
      if (generation === prepareGeneration && activeTargetKey === key) {
        preparing.value = false
        activePrepareTask = null
      }
    }
  }

  async function grant(approvedRequest: RemoteDeploymentConsentRequest): Promise<RemoteDeploymentConsentGrant | null> {
    if (granting.value) return null
    granting.value = true
    const identityKey = remoteDeploymentConsentKey(approvedRequest)
    const taskId = useBackgroundTasksStore().begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
      kind: 'component-progress', subject: copy.grantingJob, identityKey })
    try {
      const result = await commands.grantRemoteDeploymentConsent(approvedRequest)
      if (result.status === 'error') {
        fail(taskId, 'grant', identityKey, result.error, `${copy.grantFailedPrefix}${result.error.message}`)
        return null
      }
      useBackgroundTasksStore().settle(taskId)
      useMessagesStore().dismissKey(`remote-consent:grant:${identityKey}`)
      return result.data
    } catch (reason: unknown) {
      const error = worktreeError(reason)
      fail(taskId, 'grant', identityKey, error, `${copy.grantFailedPrefix}${error.message}`)
      return null
    } finally {
      granting.value = false
    }
  }

  function fail(taskId: BackgroundTaskId, phase: 'prepare' | 'grant', identityKey: string,
    error: IpcError, message: string, retry?: () => void, retryKey?: string): void {
    const tasks = useBackgroundTasksStore()
    if (phase === 'prepare') {
      tasks.abandon(taskId)
      tasks.recordFailure({ kind: 'component-progress', subject: copy.title,
        identityKey, detail: error.message }, message,
      retry === undefined ? null : { available: () => activeTargetKey === retryKey, run: retry }, true, error.code)
      return
    }
    tasks.describe(taskId, error.message)
    tasks.fail(taskId, message, null, false)
    useRemoteWorkersStore().reportConsentGrantFailure(identityKey, message)
  }

  async function list(): Promise<void> {
    listing.value = true
    listError.value = null
    try {
      const result = await retryTransientRead(() => commands.listRemoteDeploymentConsent())
      if (result.status === 'error') { listError.value = result.error; return }
      grants.value = result.data.grants
      for (const message of useMessagesStore().items) {
        if (message.key.startsWith('remote-consent-grants:unreadable:')) useMessagesStore().dismiss(message.id)
      }
      if (result.data.unreadableCount > 0) useRemoteWorkersStore().reportUnreadableRemoteConsentGrants(result.data.unreadableCount)
    } catch (reason: unknown) {
      listError.value = worktreeError(reason)
    } finally {
      listing.value = false
    }
  }

  async function revoke(target: RemoteDeploymentTarget, key: string): Promise<boolean> {
    revokingKey.value = key
    staleKey.value = null
    listError.value = null
    try {
      const result = await commands.revokeRemoteDeploymentConsent(target)
      if (result.status === 'error') {
        listError.value = result.error
        useRemoteWorkersStore().reportRemoteConsentGrantRevocationFailure(key, result.error.message)
        return false
      }
      if (!result.data) staleKey.value = key
      await list()
      if (result.data) useMessagesStore().dismissKey(`remote-consent-grants:revoke:${key}`)
      return result.data
    } catch (reason: unknown) {
      listError.value = worktreeError(reason)
      useRemoteWorkersStore().reportRemoteConsentGrantRevocationFailure(key, listError.value.message)
      return false
    } finally {
      revokingKey.value = null
    }
  }

  return {
    preparing, request, prepareError, prepare, invalidatePrepare, matchesRequest,
    granting, grant,
    grants, listing, listError, list,
    revokingKey, staleKey, revoke,
  }
}
