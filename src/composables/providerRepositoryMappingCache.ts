import { ref } from 'vue'

import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { CREDENTIAL_STORE_BUSY_CODE, CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { commands } from '@/types/generated/bindings'
import type { LinkedProviderRepository, MappedProviderRepository } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation, retryTransientRead } from '@/utils/ipcError'
import { isCredentialBusy, isCredentialPending, isTransientBusy } from '@/utils/transientErrors'

export const PROVIDER_REPOSITORY_REVALIDATION_TTL_MS = 60_000

export type ProviderMapping =
  | { kind: 'resolved'; mapped: MappedProviderRepository }
  | { kind: 'notLinked'; reason: 'unavailable' }
  | { kind: 'unavailable'; scope: 'provider'; message: string; code?: string }
  | { kind: 'credentialStoreUnavailable'; message: string; code: string }

type Entry = { key: string; value: ProviderMapping; checkedAt: number; remoteSignature: string | null }

const entries = new Map<string, Entry>()
const pending = new Map<string, { key: string; remoteSignature: string | null;
  request: Promise<ProviderMapping>; waiters: Array<() => boolean> }>()
const generations = new Map<string, number>()
const identities = new Map<string, string>()
export const providerMappingInvalidationRevision = ref(0)

function isTransientMapping(value: ProviderMapping): boolean {
  return value.kind === 'unavailable' && (isTransientBusy(value.code) || isNonFailureOperation(value))
}

export function providerMappingKey(connectionId: string, linked: LinkedProviderRepository, linkedRemoteId?: string): string {
  return JSON.stringify([connectionId, linked.providerAccountId, linked.fullPath, linkedRemoteId ?? null])
}

function identityKey(repoPath: string, identity: string): string {
  return JSON.stringify([repoPath, identity])
}

function bindIdentity(repoPath: string, identity: string): string {
  const previous = identities.get(repoPath)
  if (previous !== undefined && previous !== identity) invalidateProviderMapping(repoPath, false)
  identities.set(repoPath, identity)
  return identityKey(repoPath, identity)
}

export function cachedProviderMapping(repoPath: string, identity: string, key?: string, remoteSignature: string | null = null): Entry | null {
  const entry = entries.get(bindIdentity(repoPath, identity))
  return entry !== undefined && (key === undefined || key === entry.key)
    && (remoteSignature === null || remoteSignature === entry.remoteSignature)
    && !isCredentialPending(entry.value) && !isTransientMapping(entry.value) ? entry : null
}

export function providerMappingDue(repoPath: string, identity: string, key: string, remoteSignature: string | null): boolean {
  const entry = cachedProviderMapping(repoPath, identity, key, remoteSignature)
  return entry === null || Date.now() - entry.checkedAt >= PROVIDER_REPOSITORY_REVALIDATION_TTL_MS
}

export function invalidateProviderMapping(repoPath?: string, notify = true): void {
  if (repoPath === undefined) {
    for (const path of identities.keys()) {
      generations.set(path, (generations.get(path) ?? 0) + 1)
    }
    entries.clear()
    pending.clear()
    identities.clear()
    if (notify) providerMappingInvalidationRevision.value += 1
    return
  }
  generations.set(repoPath, (generations.get(repoPath) ?? 0) + 1)
  const identity = identities.get(repoPath)
  if (identity !== undefined) {
    const cacheKey = identityKey(repoPath, identity)
    entries.delete(cacheKey)
    pending.delete(cacheKey)
    identities.delete(repoPath)
  }
  if (notify) providerMappingInvalidationRevision.value += 1
}

export function resetProviderMappingCache(): void {
  entries.clear()
  pending.clear()
  generations.clear()
  identities.clear()
  providerMappingInvalidationRevision.value = 0
}

export function revalidateProviderMapping(
  repoPath: string,
  identity: string,
  key: string,
  connectionId: string,
  linked: LinkedProviderRepository,
  linkedRemoteId?: string,
  remoteSignature: string | null = null,
  current?: () => boolean,
): Promise<ProviderMapping> {
  const cacheKey = bindIdentity(repoPath, identity)
  const pendingEntry = pending.get(cacheKey)
  if (pendingEntry !== undefined && pendingEntry.key === key
    && pendingEntry.remoteSignature === remoteSignature) {
    if (current !== undefined) pendingEntry.waiters.push(current)
    return pendingEntry.request
  }
  if (pendingEntry !== undefined) {
    invalidateProviderMapping(repoPath, false)
    bindIdentity(repoPath, identity)
  }
  const generation = generations.get(repoPath) ?? 0
  const waiters = current === undefined ? [] : [current]
  const request = (async (): Promise<ProviderMapping> => {
    let value: ProviderMapping
    try {
      const result = await retryTransientRead(() => commands.mapLinkedProviderRepository(
        connectionId, linked.providerAccountId, linked.fullPath, linkedRemoteId ?? null,
      ), current === undefined ? {} : { wait: () => (generations.get(repoPath) ?? 0) === generation
        && waiters.some(waiter => waiter()) })
      value = result.status === 'ok'
        ? { kind: 'resolved', mapped: result.data }
        : isCredentialPending(result.error)
          ? { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code: CREDENTIAL_STORE_PENDING_CODE }
        : isCredentialBusy(result.error)
          ? { kind: 'unavailable', scope: 'provider', message: CREDENTIAL_STORE_COPY.busy, code: CREDENTIAL_STORE_BUSY_CODE }
        : classifyProviderRepositoryError(result.error) === 'unavailable'
          ? { kind: 'notLinked', reason: 'unavailable' }
          : { kind: 'unavailable', scope: 'provider', message: result.error.message, code: result.error.code }
    } catch (reason: unknown) {
      value = isCredentialPending(reason)
        ? { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code: CREDENTIAL_STORE_PENDING_CODE }
        : isCredentialBusy(reason)
        ? { kind: 'unavailable', scope: 'provider', message: CREDENTIAL_STORE_COPY.busy, code: CREDENTIAL_STORE_BUSY_CODE }
        : classifyProviderRepositoryError(reason) === 'unavailable'
        ? { kind: 'notLinked', reason: 'unavailable' }
        : { kind: 'unavailable', scope: 'provider', message: errorMessage(reason, REPOSITORY_PULL_REQUESTS_PANEL_COPY.unavailableHeading), code: ipcErrorCode(reason) }
    }
    if ((generations.get(repoPath) ?? 0) === generation && !isCredentialPending(value) && !isTransientMapping(value)) {
      entries.set(cacheKey, { key, value, checkedAt: Date.now(), remoteSignature })
    }
    return value
  })()
  pending.set(cacheKey, { key, remoteSignature, request, waiters })
  void request.finally(() => {
    if (pending.get(cacheKey)?.request === request) pending.delete(cacheKey)
  })
  return request
}
