import { computed, onScopeDispose, ref, watch, type Ref } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import {
  resolveRemoteBranchReview,
} from '@/api/remoteBranchReview'
import { REMOTE_BRANCH_REVIEW_COPY, REMOTE_BRANCH_REVIEW_UNAVAILABLE_COPY } from '@/constants/remoteBranchReview'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useReviewTabsStore, type ReviewTabSection } from '@/stores/reviewTabs'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { BranchRef, WorkspaceReview } from '@/types/generated/bindings'

export type RemoteBranchReviewState = 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'

interface RemoteBranchReviewScope {
  repoPath: string
  remoteRefName: string
  expectedOid: string
  accountPopulation: string
}

function accountPopulation(): string {
  return useProvidersStore().accounts
    .map((account) => account.connectionId)
    .sort()
    .join('\u0000')
}

export function useRemoteBranchReview(branch: Ref<BranchRef>) {
  const repository = useRepositoryStore()
  const providers = useProvidersStore()
  const state = ref<RemoteBranchReviewState>('idle')
  const unavailable = ref<string | null>(null)
  const error = ref<string | null>(null)
  const review = ref<WorkspaceReview | null>(null)
  let token = 0
  let scope: RemoteBranchReviewScope | null = null
  let disposed = false

  function snapshot(): RemoteBranchReviewScope | null {
    if (branch.value.kind !== 'remoteBranch' || repository.repoPath === null) return null
    return {
      repoPath: repository.repoPath,
      remoteRefName: branch.value.fullName,
      expectedOid: branch.value.targetSha,
      accountPopulation: accountPopulation(),
    }
  }

  function current(candidate: RemoteBranchReviewScope): boolean {
    const next = snapshot()
    return next !== null && next.repoPath === candidate.repoPath
      && next.remoteRefName === candidate.remoteRefName
      && next.expectedOid === candidate.expectedOid
      && next.accountPopulation === candidate.accountPopulation
  }

  function clear(next: RemoteBranchReviewState = 'idle'): void {
    token += 1
    scope = null
    review.value = null
    unavailable.value = null
    error.value = null
    state.value = next
  }

  function close(): void {
    clear()
  }

  async function open(): Promise<void> {
    clear()
    const request = snapshot()
    if (request === null) {
      state.value = 'unavailable'
      unavailable.value = REMOTE_BRANCH_REVIEW_UNAVAILABLE_COPY.invalidRemoteReference
      return
    }
    const owned = token
    scope = request
    state.value = 'loading'
    try {
      const resolution = await resolveRemoteBranchReview({
        repoPath: request.repoPath,
        remoteRefName: request.remoteRefName,
        expectedOid: request.expectedOid,
      })
      if (owned !== token || !current(request)) return
      if (resolution.kind === 'unavailable') {
        state.value = 'unavailable'
        unavailable.value = REMOTE_BRANCH_REVIEW_UNAVAILABLE_COPY[resolution.reason]
        return
      }
      review.value = resolution.review
      state.value = 'ready'
    } catch (reason: unknown) {
      if (owned !== token || !current(request)) return
      state.value = 'error'
      error.value = errorMessage(reason, REMOTE_BRANCH_REVIEW_COPY.resolveFailed)
    }
  }

  function currentReview(): WorkspaceReview | null {
    const target = review.value
    const captured = scope
    if (state.value !== 'ready' || target === null || captured === null || !current(captured)
      || !providers.accounts.some((account) => account.connectionId === target.connectionId)) {
      review.value = null
      state.value = 'unavailable'
      unavailable.value = REMOTE_BRANCH_REVIEW_COPY.connectionUnavailable
      return null
    }
    return target
  }

  function openReview(section?: ReviewTabSection): void {
    const target = currentReview()
    if (target === null) return
    const id = useWorkspaceStore().openReviewTab(target, `#${target.number}`)
    const tab = useReviewTabsStore().records[id]
    if (section !== undefined && tab !== undefined) tab.section = section
    useShellStore().navigate({ view: 'review', surface: useShellStore().repositorySurface })
  }

  async function openBrowser(): Promise<void> {
    const target = currentReview()
    if (target === null) return
    const captured = scope
    await providers.openRemoteBranchReviewInBrowser(target,
      () => !disposed && captured !== null && current(captured))
  }

  watch([
    () => repository.repoPath,
    () => branch.value.kind,
    () => branch.value.fullName,
    () => branch.value.targetSha,
    () => accountPopulation(),
  ], () => clear())
  onScopeDispose(() => { disposed = true; close() })

  return {
    state: computed(() => state.value),
    unavailable: computed(() => unavailable.value),
    error: computed(() => error.value),
    open,
    close,
    openReview,
    openBrowser,
  }
}
