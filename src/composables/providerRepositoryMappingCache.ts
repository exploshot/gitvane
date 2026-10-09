import { ref } from 'vue'

import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { commands } from '@/types/generated/bindings'
import type { LinkedProviderRepository, MappedProviderRepository } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

export const PROVIDER_REPOSITORY_REVALIDATION_TTL_MS = 60_000

export type ProviderMapping =
  | { kind: 'resolved'; mapped: MappedProviderRepository }
  | { kind: 'unavailable'; scope: 'provider'; message: string }

type Entry = { key: string; value: ProviderMapping; checkedAt: number; remoteSignature: string | null }

const entries = new Map<string, Entry>()
const pending = new Map<string, { key: string; request: Promise<ProviderMapping> }>()
const generations = new Map<string, number>()
export const providerMappingInvalidationRevision = ref(0)

export function providerMappingKey(connectionId: string, linked: LinkedProviderRepository, linkedRemoteId?: string): string {
  return JSON.stringify([connectionId, linked.providerAccountId, linked.fullPath, linkedRemoteId ?? null])
}

export function cachedProviderMapping(repoPath: string, key?: string, remoteSignature: string | null = null): Entry | null {
  const entry = entries.get(repoPath)
  return entry !== undefined && (key === undefined || key === entry.key)
    && (remoteSignature === null || remoteSignature === entry.remoteSignature) ? entry : null
}

export function providerMappingDue(repoPath: string, key: string, remoteSignature: string | null): boolean {
  const entry = cachedProviderMapping(repoPath, key, remoteSignature)
  return entry === null || Date.now() - entry.checkedAt >= PROVIDER_REPOSITORY_REVALIDATION_TTL_MS
}

export function invalidateProviderMapping(repoPath?: string, notify = true): void {
  if (repoPath === undefined) {
    for (const path of new Set([...entries.keys(), ...pending.keys()])) {
      generations.set(path, (generations.get(path) ?? 0) + 1)
    }
    entries.clear()
    pending.clear()
    if (notify) providerMappingInvalidationRevision.value += 1
    return
  }
  generations.set(repoPath, (generations.get(repoPath) ?? 0) + 1)
  entries.delete(repoPath)
  pending.delete(repoPath)
  if (notify) providerMappingInvalidationRevision.value += 1
}

export function resetProviderMappingCache(): void {
  entries.clear()
  pending.clear()
  generations.clear()
  providerMappingInvalidationRevision.value = 0
}

export function revalidateProviderMapping(
  repoPath: string,
  key: string,
  connectionId: string,
  linked: LinkedProviderRepository,
  linkedRemoteId?: string,
  remoteSignature: string | null = null,
): Promise<ProviderMapping> {
  const current = pending.get(repoPath)
  if (current !== undefined && current.key === key) return current.request
  if (current !== undefined) invalidateProviderMapping(repoPath, false)
  const generation = generations.get(repoPath) ?? 0
  const request = (async (): Promise<ProviderMapping> => {
    let value: ProviderMapping
    try {
      const result = await commands.mapLinkedProviderRepository(
        connectionId, linked.providerAccountId, linked.fullPath, linkedRemoteId ?? null,
      )
      value = result.status === 'ok'
        ? { kind: 'resolved', mapped: result.data }
        : { kind: 'unavailable', scope: 'provider', message: result.error.message }
    } catch (reason: unknown) {
      value = { kind: 'unavailable', scope: 'provider', message: errorMessage(reason, REPOSITORY_PULL_REQUESTS_PANEL_COPY.unavailableHeading) }
    }
    if ((generations.get(repoPath) ?? 0) === generation) {
      entries.set(repoPath, { key, value, checkedAt: Date.now(), remoteSignature })
    }
    return value
  })()
  pending.set(repoPath, { key, request })
  void request.finally(() => {
    if (pending.get(repoPath)?.request === request) pending.delete(repoPath)
  })
  return request
}
