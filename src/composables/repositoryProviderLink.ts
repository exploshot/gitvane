import { onScopeDispose, ref, watch } from 'vue'

import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { REMOTE_SESSION_ERROR_CODES, REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_GONE_ERROR_CODES, REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { REPOSITORY_PROVIDER_LEASE_BUSY_CODE, REPOSITORY_PROVIDER_LEASE_MAX_ATTEMPTS, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER, SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { usePullRequestProviderLinksStore } from '@/stores/pullRequestProviderLinks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import type { LinkedProviderRepository } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'

export type RepositoryProviderLink =
  | { kind: 'noProvider' }
  | { kind: 'notLinked'; reason: NotLinkedReason }
  | { kind: 'authorization'; message: string; code?: string }
  | { kind: 'credentialStoreUnavailable'; message: string; code: string; publishedBy?: 'providers' }
  | { kind: 'unavailable'; scope: 'repository' | 'remoteSession'; message: string; code?: string }
  | { kind: 'ambiguousRepositories'; candidates: LinkedProviderRepository[] }
  | { kind: 'connected'; repository: LinkedProviderRepository; connectionId: string; linkedRemoteId?: string }
  | { kind: 'error'; message: string; code?: string; publishedBy?: 'providers' }

async function connectedLink(linked: LinkedProviderRepository, providers: ReturnType<typeof useProvidersStore>, linkedRemoteId?: string): Promise<RepositoryProviderLink> {
  await bootstrapProviderAccounts(providers)
  if (providers.accountLoadCode === CREDENTIAL_STORE_PENDING_CODE
    || providers.unavailable.some(account => 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE
      && account.credentialStoreReason === 'promptPending')) {
    return { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable,
      code: CREDENTIAL_STORE_PENDING_CODE, publishedBy: 'providers' }
  }
  if (!providers.accountsLoaded && providers.accountLoadDetails !== null) {
    return { kind: 'error', message: providers.accountLoadDetails, publishedBy: 'providers' }
  }
  if (!providers.accountsLoaded && providers.error !== null) return { kind: 'error', message: providers.error }
  const match = providers.accounts.find(account => account.providerAccountId === linked.providerAccountId)
  if (match === undefined) return { kind: 'notLinked', reason: 'unconnectedAccount' }
  return linkedRemoteId === undefined
    ? { kind: 'connected', repository: linked, connectionId: match.connectionId }
    : { kind: 'connected', repository: linked, connectionId: match.connectionId, linkedRemoteId }
}

function unavailableForCode(code: string): RepositoryProviderLink | null {
  if (code === CREDENTIAL_STORE_PENDING_CODE) {
    return { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code }
  }
  if (code === REPOSITORY_SESSION_ERROR_CODE) {
    return { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session, code }
  }
  if (REPOSITORY_GONE_ERROR_CODES.has(code)) {
    return { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable, code }
  }
  if (REMOTE_SESSION_ERROR_CODES.has(code) || code === REMOTE_SESSION_UNAVAILABLE_ERROR_CODE) {
    return { kind: 'unavailable', scope: 'remoteSession', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.remoteSessionUnavailable, code }
  }
  return null
}

async function resolveProviderLink(repoPath: string, allowUnverified: boolean): Promise<RepositoryProviderLink> {
  const providers = useProvidersStore()
  let outcome: Awaited<ReturnType<typeof commands.resolveRepositoryProviderLink>>
  try {
    outcome = await commands.resolveRepositoryProviderLink(repoPath)
  } catch (reason: unknown) {
    const code = ipcErrorCode(reason)
    if (code !== undefined) {
      const unavailable = unavailableForCode(code)
      if (unavailable !== null) return unavailable
    }
    if (classifyProviderRepositoryError(reason) === 'unavailable') return { kind: 'notLinked', reason: 'unavailable' }
    throw reason
  }
  if (outcome.status === 'error') {
    const unavailable = unavailableForCode(outcome.error.code)
    if (unavailable !== null) return unavailable
    return classifyProviderRepositoryError(outcome.error) === 'unavailable'
      ? { kind: 'notLinked', reason: 'unavailable' }
      : { kind: 'error', message: outcome.error.message, code: outcome.error.code }
  }
  const resolution = outcome.data.resolution
  switch (resolution.kind) {
    case 'superseded': return { kind: 'notLinked', reason: 'unavailable' }
    case 'unavailable': return { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable }
    case 'noRemote': return { kind: 'noProvider' }
    case 'unrecognizedRemotes': return { kind: 'notLinked', reason: 'unrecognizedRemotes' }
    case 'unconnectedHost': return { kind: 'notLinked', reason: 'unconnectedHost' }
    case 'ambiguous': return { kind: 'ambiguousRepositories', candidates: resolution.candidates }
    // see NGG-347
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
  const repository = useRepositoryStore()
  const links = usePullRequestProviderLinksStore()
  const accountId = ref<string | null>(null)
  const failure = ref<string | null>(null)
  const tasks = useBackgroundTasksStore()
  let generation = 0
  let leaseTimer: ReturnType<typeof setTimeout> | null = null
  let leaseTask: BackgroundTaskId | null = null

  function clearLease(): void {
    if (leaseTimer !== null) clearTimeout(leaseTimer)
    leaseTimer = null
    if (leaseTask !== null) tasks.abandon(leaseTask)
    leaseTask = null
  }
  function waitForLease(path: string, owner: number, attempt: number): void {
    leaseTask ??= tasks.begin({ kind: 'component-progress', phase: 'queued', repoPath: path,
      subject: SAVED_PR_VIEW_COPY.accountPending, identityKey: path })
    tasks.reveal(leaseTask)
    const delay = Math.min(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
      REPOSITORY_PROVIDER_LEASE_RETRY_MS * REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER ** Math.min(attempt, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT))
    leaseTimer = setTimeout(() => { leaseTimer = null; void resolve(path, owner, attempt + 1) }, delay)
  }
  function reportFailure(path: string, message: string, code?: string): void {
    clearLease()
    failure.value = message
    links.reportAccountLinkFailure(path, message, code, () => repoPath() === path, async () => {
        if (repoPath() !== path) return
        const owner = ++generation
        await resolve(path, owner, 0)
      })
  }
  function retryLease(path: string, owner: number, attempt: number, message: string): void {
    if (attempt + 1 < REPOSITORY_PROVIDER_LEASE_MAX_ATTEMPTS) waitForLease(path, owner, attempt)
    else reportFailure(path, message, REPOSITORY_PROVIDER_LEASE_BUSY_CODE)
  }
  async function resolve(path: string | null, owner: number, attempt: number): Promise<void> {
    if (path === null) return
    try {
      const link = await links.resolve(path, () => resolveRepositoryProviderLink(path), () => owner === generation, 'account')
      if (owner !== generation) return
      if (link.kind === 'error' && link.code === REPOSITORY_PROVIDER_LEASE_BUSY_CODE) {
        retryLease(path, owner, attempt, link.message)
        return
      }
      clearLease()
      if ((link.kind === 'error' || link.kind === 'unavailable' || link.kind === 'authorization')
        && isNonFailureOperation({ code: link.code })) return
      if (link.kind === 'connected') {
        accountId.value = link.repository.providerAccountId
        failure.value = null
        links.clearAccountLinkFailure(path)
      } else if (link.kind === 'error' || link.kind === 'unavailable' || link.kind === 'authorization') {
        if (link.kind === 'error' && link.publishedBy === 'providers') failure.value = link.message
        else reportFailure(path, link.message, link.code)
      }
    } catch (reason: unknown) {
      if (owner === generation) {
        if (isNonFailureOperation(reason)) { clearLease(); return }
        if (ipcErrorCode(reason) === REPOSITORY_PROVIDER_LEASE_BUSY_CODE) {
          retryLease(path, owner, attempt, errorMessage(reason, SAVED_PR_VIEW_COPY.accountFailed))
          return
        }
        clearLease()
        reportFailure(path, errorMessage(reason, SAVED_PR_VIEW_COPY.accountFailed), ipcErrorCode(reason))
      }
    }
  }

  watch(() => [repoPath(), repository.repoPath, repository.loadState, repository.loadGeneration] as const,
    ([path, activePath, loadState]) => {
      generation += 1
      clearLease()
      accountId.value = null
      failure.value = null
      void resolve(path !== null && path === activePath && loadState !== 'ready' ? null : path, generation, 0)
    }, { immediate: true })
  onScopeDispose(() => { generation += 1; clearLease() })
  return { accountId, failure }
}
