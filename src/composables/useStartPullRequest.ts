import { computed, ref, watch, type Ref } from 'vue'

import { commands, type BranchRef, type ResolveRemoteBranchReviewRequest } from '@/types/generated/bindings'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'

const { unavailable } = CONTEXT_MENU_COPY

function message(reason: unknown): string {
  return reason instanceof Error ? reason.message : unavailable.remoteNotLinked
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
  const error = ref<string | null>(null)
  let token = 0
  let prepared: ResolveRemoteBranchReviewRequest | null = null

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

  function refusalReason(refusal: unknown): string {
    if (refusal === null || typeof refusal !== 'object' || !('kind' in refusal)
      || refusal.kind !== 'pullRequestStart' || !('reason' in refusal)) return unavailable.remoteNotLinked
    if (refusal.reason === 'disconnectedAccount') return unavailable.connectProviderAccount
    if (refusal.reason === 'unsupportedHost') {
      return providers.accounts.some(account => account.kind === 'gitHub' && account.deployment === 'selfHosted')
        ? unavailable.githubEnterpriseStartPr
        : unavailable.selfHostedStartPr
    }
    if (refusal.reason === 'missingDefaultBranch') return unavailable.missingDefaultBranch
    if (refusal.reason === 'staleRemoteBranch') return unavailable.staleRemoteBranch
    return unavailable.remoteNotLinked
  }

  async function check(): Promise<void> {
    const owned = ++token
    prepared = null
    error.value = null
    const candidate = request()
    if (candidate === null) { reason.value = unavailable.remoteNotLinked; return }
    if (providers.accounts.length === 0) { reason.value = unavailable.connectProviderAccount; return }
    reason.value = unavailable.reviewLoading
    try {
      const result = await commands.checkStartPullRequest(candidate)
      if (owned !== token || !sameRequest(request(), candidate)) return
      if (result.status === 'error') {
        reason.value = refusalReason(result.error.refusal)
        return
      }
      prepared = candidate
      reason.value = null
    } catch (cause: unknown) {
      if (owned !== token) return
      reason.value = message(cause)
    }
  }

  async function open(): Promise<void> {
    const candidate = prepared
    if (candidate === null || !sameRequest(request(), candidate)) {
      error.value = unavailable.staleRemoteBranch
      return
    }
    try {
      const result = await commands.startPullRequestInBrowser(candidate)
      if (result.status === 'error') {
        error.value = result.error.message
        reason.value = refusalReason(result.error.refusal)
      }
    } catch (cause: unknown) {
      error.value = message(cause)
    }
  }

  function close(): void { token += 1; prepared = null }

  watch([branch, () => repository.repoPath, () => providers.accounts.length], close)
  return { reason: computed(() => reason.value), error: computed(() => error.value), check, open, close }
}
