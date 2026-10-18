import { computed, onScopeDispose, ref, watch, type Ref } from 'vue'

import { commands } from '@/api/ipcCommands'
import type { BranchRef, ResolveRemoteBranchReviewRequest } from '@/types/generated/bindings'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { startPullRequestFailureKey, useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'

const { unavailable } = CONTEXT_MENU_COPY
const REMOTE_REF_PREFIX = 'refs/remotes/'
const REMOTE_REF_SEPARATOR = '/'
const GITHUB_HOST_LABELS = new Set(['ghe', 'github'])
const GITLAB_HOST_LABEL = 'gitlab'

function message(reason: unknown): string {
  return reason instanceof Error && reason.message.length > 0 ? reason.message : unavailable.startPrCheckFailed
}

function remoteHost(url: string): string | null {
  try {
    if (url.includes('://')) return new URL(url).hostname.toLowerCase()
    const match = /^[^@]+@([^:]+):/.exec(url)
    return match?.[1]?.toLowerCase() ?? null
  } catch {
    return null
  }
}

function sameRequest(left: ResolveRemoteBranchReviewRequest | null, right: ResolveRemoteBranchReviewRequest): boolean {
  return left !== null && left.repoPath === right.repoPath
    && left.remoteRefName === right.remoteRefName && left.expectedOid === right.expectedOid
}

export function useStartPullRequest(branch: Ref<BranchRef | null>) {
  const repository = useRepositoryStore()
  const providers = useProvidersStore()
  const reason = ref<string | null>(providers.accounts.length === 0
    ? unavailable.connectProviderAccount : unavailable.remoteNotLinked)
  let token = 0
  onScopeDispose(() => { token += 1 })
  let prepared: ResolveRemoteBranchReviewRequest | null = null
  let opening = false

  function unsupportedHostReason(candidate: ResolveRemoteBranchReviewRequest): string {
    const remote = repository.remoteEntries.find(entry =>
      candidate.remoteRefName.startsWith(`${REMOTE_REF_PREFIX}${entry.name}${REMOTE_REF_SEPARATOR}`))
    const host = remote === undefined ? null : remoteHost(remote.sanitizedUrl)
    if (host === null) return unavailable.unsupportedProviderHost
    const label = host.split('.')[0]
    if (label !== undefined && GITHUB_HOST_LABELS.has(label)) return unavailable.githubEnterpriseStartPr
    return label === GITLAB_HOST_LABEL ? unavailable.selfHostedStartPr : unavailable.unsupportedProviderHost
  }

  function request(): ResolveRemoteBranchReviewRequest | null {
    const selected = branch.value
    const path = repository.repoPath
    if (selected === null || path === null) return null
    const remote = selected.kind === 'remoteBranch' ? selected
      : selected.kind === 'localBranch' && selected.upstream !== null
        ? repository.branches.find(candidate => candidate.fullName === `refs/remotes/${selected.upstream}`)
        : undefined
    if (remote === undefined || remote.kind !== 'remoteBranch') return null
    return { repoPath: path, remoteRefName: remote.fullName, expectedOid: remote.targetSha }
  }

  function refusalReason(refusal: unknown, candidate: ResolveRemoteBranchReviewRequest): string | null {
    if (refusal === null || typeof refusal !== 'object' || !('kind' in refusal)
      || refusal.kind !== 'pullRequestStart' || !('reason' in refusal)) return null
    if (refusal.reason === 'disconnectedAccount') return unavailable.connectProviderAccount
    if (refusal.reason === 'unsupportedHost') return unsupportedHostReason(candidate)
    if (refusal.reason === 'missingDefaultBranch') return unavailable.missingDefaultBranch
    if (refusal.reason === 'defaultBranch') return unavailable.defaultBranchStartPr
    if (refusal.reason === 'staleRemoteBranch') return unavailable.staleRemoteBranch
    return unavailable.remoteNotLinked
  }

  async function check(): Promise<void> {
    const owned = ++token
    prepared = null
    const candidate = request()
    if (candidate === null) {
      reason.value = repository.repoPath === null
        ? unavailable.startPrRequiresRepository : unavailable.startPrRequiresRemoteBranch
      return
    }
    if (providers.accounts.length === 0) { reason.value = unavailable.connectProviderAccount; return }
    reason.value = unavailable.reviewLoading
    try {
      const result = await commands.checkStartPullRequest(candidate)
      if (owned !== token || !sameRequest(request(), candidate)) return
      if (result.status === 'error') {
        reason.value = refusalReason(result.error.refusal, candidate) ?? (result.error.message || unavailable.startPrCheckFailed)
        return
      }
      prepared = candidate
      reason.value = null
      useMessagesStore().dismissKey(startPullRequestFailureKey(candidate.repoPath, null))
    } catch (cause: unknown) {
      if (owned !== token || !sameRequest(request(), candidate)) return
      reason.value = message(cause)
    }
  }

  async function open(): Promise<void> {
    const candidate = prepared
    if (candidate === null || !sameRequest(request(), candidate)) {
      await providers.startPullRequestInBrowser(null, () => true, repository.repoPath)
      return
    }
    const owned = token
    opening = true
    try {
      const result = await providers.startPullRequestInBrowser(candidate,
        () => owned === token && sameRequest(request(), candidate))
      if (owned !== token || !sameRequest(request(), candidate)) return
      if (result !== null && result.status === 'error') {
        reason.value = refusalReason(result.error.refusal, candidate) ?? (result.error.message || unavailable.startPrCheckFailed)
      }
    } catch (cause: unknown) {
      if (owned !== token || !sameRequest(request(), candidate)) return
      reason.value = message(cause)
    } finally {
      opening = false
    }
  }

  function close(): void {
    if (!opening) token += 1
    prepared = null
  }

  watch([
    () => request()?.repoPath,
    () => request()?.remoteRefName,
    () => request()?.expectedOid,
    () => providers.accounts.map(account => account.connectionId).sort().join('\u0000'),
  ], () => {
    token += 1
    prepared = null
    reason.value = unavailable.staleRemoteBranch
  })
  return { reason: computed(() => reason.value), check, open, close }
}
