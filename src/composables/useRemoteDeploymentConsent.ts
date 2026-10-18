import { ref } from 'vue'

import { worktreeError } from '@/composables/useWorktrees'
import { REMOTE_CONSENT_COPY as copy, remoteConsentPrepareErrorMessage, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import type { BackgroundFailureId, BackgroundTaskId } from '@/stores/backgroundTasks'
import type {
  IpcError, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
} from '@/types/generated/bindings'

export function useRemoteDeploymentConsent() {
  let prepareGeneration = 0
  let activeTargetKey: string | null = null
  let activePrepareTask: BackgroundTaskId | null = null
  let activePrepareFailure: { key: string; id: BackgroundFailureId | null } | null = null
  const preparing = ref(false)
  const request = ref<RemoteDeploymentConsentRequest | null>(null)

  const granting = ref(false)

  const grants = ref<RemoteDeploymentConsentGrant[]>([])
  const listing = ref(false)
  const listError = ref<IpcError | null>(null)

  const revokingKey = ref<string | null>(null)
  const staleKey = ref<string | null>(null)

  function targetKey(target: RemoteDeploymentTarget): string {
    return JSON.stringify([target.schemaVersion, remoteDeploymentConsentKey(target)])
  }

  function prepareMessageKey(key: string, contained: boolean): string {
    return JSON.stringify([copy.preparingJob, key, contained])
  }

  function invalidatePrepare(): void {
    prepareGeneration += 1
    activeTargetKey = null
    preparing.value = false
    request.value = null
    if (activePrepareTask !== null) useBackgroundTasksStore().abandon(activePrepareTask)
    activePrepareTask = null
    if (activePrepareFailure !== null) {
      useMessagesStore().dismissKey(activePrepareFailure.key)
      if (activePrepareFailure.id !== null) useBackgroundTasksStore().dismiss(activePrepareFailure.id)
      activePrepareFailure = null
    }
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
    request.value = null
    const taskId = useBackgroundTasksStore().begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
      kind: 'component-progress', subject: copy.title, detail: copy.preparingJob,
      identityKey: JSON.stringify([key, contained]) })
    activePrepareTask = taskId
    try {
      const result = contained
        ? await retryTransientRead(() => commands.prepareRemoteWorkerConsent(target))
        : await retryTransientRead(() => commands.prepareRemoteDeploymentConsent(target))
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      if (result.status === 'error') {
        failPrepare(taskId, target, contained, result.error,
          `${copy.prepareFailedPrefix}${remoteConsentPrepareErrorMessage(result.error)}`)
        return null
      }
      if (result.data.resourceBundleStatus === undefined) {
        failPrepare(taskId, target, contained, { code: 'validation', message: copy.missingResourceBundleStatus },
          copy.missingResourceBundleStatus)
        return null
      }
      request.value = result.data
      if (result.data.resourceBundleStatus === 'failedVerification') {
        useRemoteWorkersStore().reportConsentBundleFailure(remoteDeploymentConsentKey(target))
      }
      else useMessagesStore().dismissKey(`remote-consent:bundle:${remoteDeploymentConsentKey(target)}`)
      useBackgroundTasksStore().settle(taskId)
      const messageKey = prepareMessageKey(key, contained)
      useMessagesStore().dismissKey(messageKey)
      activePrepareFailure = null
      return result.data
    } catch (reason: unknown) {
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      const error = worktreeError(reason)
      failPrepare(taskId, target, contained, error,
        `${copy.prepareFailedPrefix}${remoteConsentPrepareErrorMessage(error)}`)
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
        failGrant(taskId, identityKey, result.error, `${copy.grantFailedPrefix}${result.error.message}`)
        return null
      }
      useBackgroundTasksStore().settle(taskId)
      useMessagesStore().dismissKey(`remote-consent:grant:${identityKey}`)
      return result.data
    } catch (reason: unknown) {
      const error = worktreeError(reason)
      failGrant(taskId, identityKey, error, `${copy.grantFailedPrefix}${error.message}`)
      return null
    } finally {
      granting.value = false
    }
  }

  function failPrepare(taskId: BackgroundTaskId, target: RemoteDeploymentTarget, contained: boolean,
    error: IpcError, message: string): void {
    if (isNonFailureOperation(error) || isTransientBusy(error)) {
      useBackgroundTasksStore().abandon(taskId)
      return
    }
    const targetIdentity = targetKey(target)
    const key = prepareMessageKey(targetIdentity, contained)
    const generation = prepareGeneration
    const available = (): boolean => generation === prepareGeneration
      && activeTargetKey === targetIdentity && !preparing.value
    const retry = async (): Promise<void> => {
      if (!available()) return
      await prepare(target, contained)
    }
    const failureId = useBackgroundTasksStore().fail(taskId, message, null, false, error.code)
    activePrepareFailure = { key, id: failureId }
    useMessagesStore().add({ key, identity: { kind: 'component-progress', subject: key },
      failure: { kind: 'component-progress', code: error.code }, severity: 'error',
      source: copy.title, text: message,
      action: { label: BACKGROUND_TASK_COPY.retry, disabled: () => !available(), run: retry } })
  }

  function failGrant(taskId: BackgroundTaskId, identityKey: string, error: IpcError, message: string): void {
    const tasks = useBackgroundTasksStore()
    if (isNonFailureOperation(error) || isTransientBusy(error)) {
      tasks.abandon(taskId)
      return
    }
    tasks.describe(taskId, error.message)
    tasks.fail(taskId, message, null, false, error.code)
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
        if (!isNonFailureOperation(result.error) && !isTransientBusy(result.error)) {
          useRemoteWorkersStore().reportRemoteConsentGrantRevocationFailure(key, result.error.message)
        }
        return false
      }
      if (!result.data) staleKey.value = key
      await list()
      if (result.data) useMessagesStore().dismissKey(`remote-consent-grants:revoke:${key}`)
      return result.data
    } catch (reason: unknown) {
      listError.value = worktreeError(reason)
      if (!isNonFailureOperation(listError.value) && !isTransientBusy(listError.value)) {
        useRemoteWorkersStore().reportRemoteConsentGrantRevocationFailure(key, listError.value.message)
      }
      return false
    } finally {
      revokingKey.value = null
    }
  }

  return {
    preparing, request, prepare, invalidatePrepare, matchesRequest,
    granting, grant,
    grants, listing, listError, list,
    revokingKey, staleKey, revoke,
  }
}
