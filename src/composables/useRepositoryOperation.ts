import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import type { ConflictLoadState } from '@/composables/useConflicts'
import { integrationBranchName } from '@/constants/branchIntegration'
import { REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'
import { shortOid } from '@/constants/oid'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useConflictStore } from '@/stores/conflict'
import { useRebaseStore } from '@/stores/rebase'
import { CHERRY_PICK_COPY } from '@/constants/cherryPick'
import { useCherryPickStore } from '@/stores/cherryPick'
import { useRepositoryStore } from '@/stores/repository'
import type { BranchIntegrationRequest, RebaseRecovery, StatusEntry } from '@/types/generated/bindings'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

export type RepositoryOperationKind = 'rebase' | 'merge' | 'interactiveRebase' | 'workingTree' | 'cherryPick'

export interface RepositoryOperation {
  kind: RepositoryOperationKind
  label: string
  conflicts: number | null
  canContinue: boolean
  canAbort: boolean
}

export interface RepositoryOperationInput {
  mergeRequest: BranchIntegrationRequest | null
  rebaseRequest: BranchIntegrationRequest | null
  integrationPending: boolean
  conflictPath: string | null
  conflictLoadState: ConflictLoadState
  conflictCount: number
  integrationConflictReady: boolean
  rebaseRecovery: RebaseRecovery | null
  rebaseBusy: boolean
  rebaseRecoveriesReady: boolean
  statusEntries: readonly StatusEntry[]
  cherryPickInProgress: boolean
  cherryPickReady: boolean
  cherryPickPending: boolean
  cherryPickConflictReady: boolean
}

function branchLabel(reference: string): string {
  return visibleRepositoryText(integrationBranchName(reference))
}

function isConflicted(entry: StatusEntry): boolean {
  return entry.indexStatus === 'conflicted' || entry.worktreeStatus === 'conflicted'
}

export function describeRepositoryOperation(input: RepositoryOperationInput): RepositoryOperation | null {
  const integration = input.rebaseRequest ?? input.mergeRequest
  if (integration !== null) {
    const loaded = input.integrationConflictReady && input.conflictLoadState === 'ready' ? input.conflictCount : null
    return {
      kind: input.rebaseRequest !== null ? 'rebase' : 'merge',
      label: input.rebaseRequest !== null
        ? copy.rebasing(branchLabel(integration.sourceRef), branchLabel(integration.targetRef))
        : copy.merging(branchLabel(integration.sourceRef), branchLabel(integration.targetRef)),
      conflicts: loaded,
      canContinue: !input.integrationPending && loaded === 0,
      canAbort: !input.integrationPending,
    }
  }
  const recovery = input.rebaseRecovery
  const sequencerPath = recovery?.phase === 'conflict' ? recovery.execution.pause?.sequencerPath ?? null : null
  if (recovery !== null && sequencerPath !== null) {
    const loaded = input.conflictPath === sequencerPath && input.conflictLoadState === 'ready' ? input.conflictCount : null
    return {
      kind: 'interactiveRebase',
      label: copy.interactiveRebase(shortOid(recovery.plan.headOid), shortOid(recovery.plan.upstreamOid)),
      conflicts: loaded,
      canContinue: !input.rebaseBusy && input.rebaseRecoveriesReady && recovery.canContinue && loaded === 0,
      canAbort: !input.rebaseBusy && input.rebaseRecoveriesReady && recovery.canAbort,
    }
  }
  if (input.cherryPickInProgress) {
    const loaded = input.cherryPickConflictReady && input.conflictLoadState === 'ready' ? input.conflictCount : null
    return {
      kind: 'cherryPick', label: CHERRY_PICK_COPY.stopped, conflicts: loaded,
      canContinue: input.cherryPickReady && !input.cherryPickPending && loaded === 0,
      canAbort: input.cherryPickReady && !input.cherryPickPending,
    }
  }
  const unmerged = input.statusEntries.filter(isConflicted).length
  if (unmerged === 0) return null
  return { kind: 'workingTree', label: copy.workingTree, conflicts: unmerged, canContinue: false, canAbort: false }
}

export function useRepositoryOperation(): ComputedRef<RepositoryOperation | null> {
  const repository = useRepositoryStore()
  const integration = useBranchIntegrationStore()
  const conflict = useConflictStore()
  const rebase = useRebaseStore()
  const cherryPick = useCherryPickStore()
  return computed(() => {
    const path = repository.repoPath
    const session = path === null ? null : rebase.sessions[path] ?? null
    const cherryPickSession = path === null ? null : cherryPick.sessions[path] ?? null
    const integrationRequest = integration.rebaseRequest ?? integration.mergeRequest
    const integrationPath = integration.rebasePause?.sequencerPath ?? integration.mergeWorktreePath
    return describeRepositoryOperation({
      mergeRequest: integration.mergeRequest,
      rebaseRequest: integration.rebaseRequest,
      integrationPending: integration.pending,
      conflictPath: conflict.repoPath,
      conflictLoadState: conflict.loadState,
      conflictCount: conflict.conflicts.length,
      integrationConflictReady: integrationRequest !== null && integrationPath !== null
        && conflict.repoPath === integrationPath && conflict.admission?.request === integrationRequest,
      rebaseRecovery: session?.recovery ?? null,
      rebaseBusy: session?.busy ?? false,
      rebaseRecoveriesReady: session?.recoveryState === 'ready',
      cherryPickInProgress: cherryPickSession?.inProgress ?? false,
      cherryPickReady: cherryPickSession?.ready ?? false,
      cherryPickPending: cherryPickSession?.pending ?? false,
      cherryPickConflictReady: path !== null && conflict.repoPath === path && conflict.admission === null,
      statusEntries: repository.stagingError === null ? repository.status?.entries ?? [] : [],
    })
  })
}
