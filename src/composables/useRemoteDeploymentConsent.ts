import { ref } from 'vue'

import { worktreeError } from '@/composables/useWorktrees'
import { remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { commands } from '@/api/ipcCommands'
import type {
  IpcError, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
} from '@/types/generated/bindings'

export function useRemoteDeploymentConsent() {
  let prepareGeneration = 0
  let activeTargetKey: string | null = null
  const preparing = ref(false)
  const request = ref<RemoteDeploymentConsentRequest | null>(null)
  const prepareError = ref<IpcError | null>(null)

  const granting = ref(false)
  const grantError = ref<IpcError | null>(null)

  const grants = ref<RemoteDeploymentConsentGrant[]>([])
  const unreadableCount = ref(0)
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
  }

  function matchesRequest(target: RemoteDeploymentTarget | null): boolean {
    return target !== null && request.value !== null && activeTargetKey === targetKey(target)
  }

  async function prepare(target: RemoteDeploymentTarget, contained = false): Promise<RemoteDeploymentConsentRequest | null> {
    const generation = ++prepareGeneration
    const key = targetKey(target)
    activeTargetKey = key
    preparing.value = true
    prepareError.value = null
    request.value = null
    try {
      const result = contained
        ? await commands.prepareRemoteWorkerConsent(target)
        : await commands.prepareRemoteDeploymentConsent(target)
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      if (result.status === 'error') { prepareError.value = result.error; return null }
      request.value = result.data
      return result.data
    } catch (reason: unknown) {
      if (generation !== prepareGeneration || activeTargetKey !== key) return null
      prepareError.value = worktreeError(reason)
      return null
    } finally {
      if (generation === prepareGeneration && activeTargetKey === key) preparing.value = false
    }
  }

  async function grant(approvedRequest: RemoteDeploymentConsentRequest): Promise<RemoteDeploymentConsentGrant | null> {
    granting.value = true
    grantError.value = null
    try {
      const result = await commands.grantRemoteDeploymentConsent(approvedRequest)
      if (result.status === 'error') { grantError.value = result.error; return null }
      return result.data
    } catch (reason: unknown) {
      grantError.value = worktreeError(reason)
      return null
    } finally {
      granting.value = false
    }
  }

  async function list(): Promise<void> {
    listing.value = true
    listError.value = null
    try {
      const result = await commands.listRemoteDeploymentConsent()
      if (result.status === 'error') { listError.value = result.error; return }
      grants.value = result.data.grants
      unreadableCount.value = result.data.unreadableCount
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
      if (result.status === 'error') { listError.value = result.error; return false }
      if (!result.data) staleKey.value = key
      await list()
      return result.data
    } catch (reason: unknown) {
      listError.value = worktreeError(reason)
      return false
    } finally {
      revokingKey.value = null
    }
  }

  return {
    preparing, request, prepareError, prepare, invalidatePrepare, matchesRequest,
    granting, grantError, grant,
    grants, unreadableCount, listing, listError, list,
    revokingKey, staleKey, revoke,
  }
}
