import { ref, watch } from 'vue'

import { bootstrapProviderAccounts, observeProviderCheckout } from '@/composables/useProviderAccountsBootstrap'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/types/generated/bindings'
import type { LinkedProviderRepository } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

export type RepositoryProviderLink =
  | { kind: 'notLinked'; reason: NotLinkedReason }
  | { kind: 'ambiguousRepositories'; candidates: LinkedProviderRepository[] }
  | { kind: 'connected'; repository: LinkedProviderRepository; connectionId: string; linkedRemoteId?: string }
  | { kind: 'error'; message: string }

async function connectedLink(repoPath: string, linked: LinkedProviderRepository, linkedRemoteId?: string): Promise<RepositoryProviderLink> {
  await bootstrapProviderAccounts(repoPath)
  const providers = useProvidersStore()
  if (!providers.accountsLoaded && providers.error !== null) return { kind: 'error', message: providers.accountLoadDetails ?? providers.error }
  const match = providers.accounts.find(account => account.providerAccountId === linked.providerAccountId)
  if (match === undefined) return { kind: 'notLinked', reason: 'unconnectedAccount' }
  return linkedRemoteId === undefined
    ? { kind: 'connected', repository: linked, connectionId: match.connectionId }
    : { kind: 'connected', repository: linked, connectionId: match.connectionId, linkedRemoteId }
}

async function resolveProviderLink(repoPath: string, allowUnverified: boolean): Promise<RepositoryProviderLink> {
  observeProviderCheckout(repoPath)
  const outcome = await commands.resolveRepositoryProviderLink(repoPath)
  if (outcome.status === 'error') return { kind: 'error', message: outcome.error.message }
  const resolution = outcome.data.resolution
  switch (resolution.kind) {
    case 'unavailable': return { kind: 'notLinked', reason: 'unavailable' }
    case 'noRemote': return { kind: 'notLinked', reason: 'noRemote' }
    case 'unrecognizedRemotes': return { kind: 'notLinked', reason: 'unrecognizedRemotes' }
    case 'unconnectedHost': return { kind: 'notLinked', reason: 'unconnectedHost' }
    case 'ambiguous': return { kind: 'ambiguousRepositories', candidates: resolution.candidates }
    // see NGG-347: an unconfirmed single candidate stays unresolved.
    // see NGG-1642: a persisted numeric project id still reaches the by-id
    // check after a rename.
    case 'unverified': {
      const linkedRemoteId = resolution.linkedRemoteId ?? undefined
      return allowUnverified || linkedRemoteId !== undefined
        ? connectedLink(repoPath, resolution.repository, linkedRemoteId)
        : { kind: 'notLinked', reason: 'unverifiedCandidate' }
    }
    // see NGG-330 review: both only arise after the same cache confirmation
    // as `resolved` (repository_provider_link_commands.rs:196-199,113-119);
    // the conflict is local link bookkeeping, not remote identity.
    case 'resolved':
    case 'alreadyLinkedElsewhere':
    case 'providerRepositoryAlreadyLinked':
      return connectedLink(repoPath, resolution.repository)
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
      else if (link.kind === 'error') failure.value = link.message
    } catch (reason: unknown) {
      if (owner === generation) failure.value = errorMessage(reason, SAVED_PR_VIEW_COPY.accountFailed)
    }
  }

  watch(repoPath, path => { void resolve(path) }, { immediate: true })
  return { accountId, failure }
}
