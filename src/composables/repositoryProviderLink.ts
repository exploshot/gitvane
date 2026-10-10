import { ref, watch } from 'vue'

import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { REPOSITORY_SESSION_ERROR_CODE, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/api/ipcCommands'
import type { LinkedProviderRepository } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

export type RepositoryProviderLink =
  | { kind: 'notLinked'; reason: NotLinkedReason }
  | { kind: 'authorization'; message: string }
  | { kind: 'unavailable'; scope: 'repository'; message: string }
  | { kind: 'ambiguousRepositories'; candidates: LinkedProviderRepository[] }
  | { kind: 'connected'; repository: LinkedProviderRepository; connectionId: string; linkedRemoteId?: string }
  | { kind: 'error'; message: string }

async function connectedLink(linked: LinkedProviderRepository, providers: ReturnType<typeof useProvidersStore>, linkedRemoteId?: string): Promise<RepositoryProviderLink> {
  await bootstrapProviderAccounts(providers)
  if (!providers.accountsLoaded && providers.error !== null) return { kind: 'error', message: providers.accountLoadDetails ?? providers.error }
  const match = providers.accounts.find(account => account.providerAccountId === linked.providerAccountId)
  if (match === undefined) return { kind: 'notLinked', reason: 'unconnectedAccount' }
  return linkedRemoteId === undefined
    ? { kind: 'connected', repository: linked, connectionId: match.connectionId }
    : { kind: 'connected', repository: linked, connectionId: match.connectionId, linkedRemoteId }
}

async function resolveProviderLink(repoPath: string, allowUnverified: boolean): Promise<RepositoryProviderLink> {
  const providers = useProvidersStore()
  let outcome: Awaited<ReturnType<typeof commands.resolveRepositoryProviderLink>>
  try {
    outcome = await commands.resolveRepositoryProviderLink(repoPath)
  } catch (reason: unknown) {
    if (typeof reason === 'object' && reason !== null && 'code' in reason
      && reason.code === REPOSITORY_SESSION_ERROR_CODE) {
      return { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session }
    }
    if (typeof reason === 'object' && reason !== null && 'code' in reason
      && typeof reason.code === 'string' && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(reason.code)) {
      return { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable }
    }
    throw reason
  }
  if (outcome.status === 'error') return outcome.error.code === REPOSITORY_SESSION_ERROR_CODE
    ? { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session }
    : REPOSITORY_UNAVAILABLE_ERROR_CODES.has(outcome.error.code)
    ? { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable }
    : { kind: 'error', message: outcome.error.message }
  const resolution = outcome.data.resolution
  switch (resolution.kind) {
    case 'unavailable': return { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable }
    case 'noRemote': return { kind: 'notLinked', reason: 'noRemote' }
    case 'unrecognizedRemotes': return { kind: 'notLinked', reason: 'unrecognizedRemotes' }
    case 'unconnectedHost': return { kind: 'notLinked', reason: 'unconnectedHost' }
    case 'ambiguous': return { kind: 'ambiguousRepositories', candidates: resolution.candidates }
    // see NGG-347: an unconfirmed single candidate stays unresolved.
    // see NGG-1642
    case 'unverified': {
      const linkedRemoteId = resolution.linkedRemoteId ?? undefined
      return allowUnverified || linkedRemoteId !== undefined
        ? connectedLink(resolution.repository, providers, linkedRemoteId)
        : { kind: 'notLinked', reason: 'unverifiedCandidate' }
    }
    // see NGG-330
    case 'resolved':
    case 'alreadyLinkedElsewhere':
    case 'providerRepositoryAlreadyLinked':
      return connectedLink(resolution.repository, providers)
  }
}

export function resolveRepositoryProviderLink(repoPath: string): Promise<RepositoryProviderLink> {
  return resolveProviderLink(repoPath, false)
}

export function resolveRepositoryIssueProviderLink(repoPath: string): Promise<RepositoryProviderLink> {
  return resolveProviderLink(repoPath, true)
}

export function useRepositoryProviderAccount(repoPath: () => string | null) {
  const accountId = ref<string | null>(null)
  const failure = ref<string | null>(null)
  let generation = 0

  async function resolve(path: string | null): Promise<void> {
    const owner = ++generation
    accountId.value = null
    failure.value = null
    if (path === null) return
    try {
      const link = await resolveRepositoryProviderLink(path)
      if (owner !== generation) return
      if (link.kind === 'connected') accountId.value = link.repository.providerAccountId
      else if (link.kind === 'error' || link.kind === 'unavailable' || link.kind === 'authorization') failure.value = link.message
    } catch (reason: unknown) {
      if (owner === generation) failure.value = errorMessage(reason, SAVED_PR_VIEW_COPY.accountFailed)
    }
  }

  watch(repoPath, path => { void resolve(path) }, { immediate: true })
  return { accountId, failure }
}
