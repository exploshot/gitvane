import { describe, expect, it } from 'vitest'

import { describeRepositoryOperation } from '@/composables/useRepositoryOperation'
import type { RepositoryOperationInput } from '@/composables/useRepositoryOperation'
import { REPOSITORY_HEADER_COPY } from '@/constants/repositoryHeader'
import type { BranchIntegrationRequest, RebaseRecovery, StatusEntry } from '@/types/generated/bindings'

const request: BranchIntegrationRequest = {
  sourceRef: 'refs/heads/phase3', targetRef: 'refs/heads/main',
  expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase',
}
const clean: StatusEntry = { path: 'clean.txt', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' }
const unmerged: StatusEntry = { path: 'story.txt', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' }

function recovery(phase: RebaseRecovery['phase']): RebaseRecovery {
  return {
    plan: { upstreamOid: 'c'.repeat(40), headOid: 'd'.repeat(40), steps: [] },
    execution: { sequencerHeadOid: 'e'.repeat(40), appliedStepCount: 1, pause: { sequencerPath: '/seq', editCommitOid: 'f'.repeat(40), nextStepIndex: 1 } },
    phase, canContinue: true, canAbort: true, detail: '',
  }
}

function input(overrides: Partial<RepositoryOperationInput>): RepositoryOperationInput {
  return {
    mergeRequest: null, rebaseRequest: null, integrationPending: false,
    conflictPath: null, conflictLoadState: 'idle', conflictCount: 0, integrationConflictReady: false,
    rebaseRecovery: null, rebaseBusy: false, rebaseRecoveriesReady: true, statusEntries: [],
    cherryPickInProgress: false, cherryPickReady: false, cherryPickPending: false, cherryPickConflictReady: false,
    ...overrides,
  }
}

describe('repository operation state', () => {
  it('reports no operation outside a conflicted merge, rebase or cherry-pick', () => {
    const entries = [clean]
    expect(entries.length).toBeGreaterThan(0)
    expect(describeRepositoryOperation(input({ statusEntries: entries }))).toBeNull()
    expect(describeRepositoryOperation(input({ rebaseRecovery: recovery('edit') }))).toBeNull()
  })

  it('describes a conflicted branch rebase and enables Continue only once every conflict is resolved', () => {
    const pending = describeRepositoryOperation(input({ rebaseRequest: request, conflictLoadState: 'ready', conflictCount: 3, integrationConflictReady: true }))
    expect(pending).toEqual({ kind: 'rebase', label: REPOSITORY_HEADER_COPY.rebasing('phase3', 'main'), conflicts: 3, canContinue: false, canAbort: true })
    expect(describeRepositoryOperation(input({ rebaseRequest: request, conflictLoadState: 'ready', conflictCount: 0, integrationConflictReady: true }))?.canContinue).toBe(true)
    expect(describeRepositoryOperation(input({ rebaseRequest: request }))?.conflicts).toBeNull()
    expect(describeRepositoryOperation(input({ rebaseRequest: request, integrationPending: true }))?.canAbort).toBe(false)
  })

  it('describes a conflicted branch merge', () => {
    const merge = describeRepositoryOperation(input({ mergeRequest: { ...request, operation: 'merge' } }))
    expect(merge?.kind).toBe('merge')
    expect(merge?.label).toBe(REPOSITORY_HEADER_COPY.merging('phase3', 'main'))
  })

  it('keeps a new merge pending when the ready conflict list belongs to an earlier operation', () => {
    const merge = describeRepositoryOperation(input({ mergeRequest: { ...request, operation: 'merge' },
      conflictLoadState: 'ready', conflictCount: 0, integrationConflictReady: false }))
    expect(merge?.conflicts).toBeNull()
    expect(merge?.canContinue).toBe(false)
  })

  it('describes an interactive rebase stopped on conflicts in its sequencer', () => {
    const stopped = describeRepositoryOperation(input({ rebaseRecovery: recovery('conflict'), conflictPath: '/seq', conflictLoadState: 'ready', conflictCount: 2 }))
    expect(stopped?.kind).toBe('interactiveRebase')
    expect(stopped?.conflicts).toBe(2)
    expect(stopped?.canContinue).toBe(false)
    expect(describeRepositoryOperation(input({ rebaseRecovery: recovery('conflict'), conflictPath: '/other', conflictLoadState: 'ready' }))?.conflicts).toBeNull()
  })

  it('keeps cherry-pick continuation disabled until its own conflicts are loaded and resolved', () => {
    const paused = input({ cherryPickInProgress: true, cherryPickReady: true,
      cherryPickConflictReady: true, conflictLoadState: 'ready', conflictCount: 2 })
    expect(describeRepositoryOperation(paused)?.kind).toBe('cherryPick')
    expect(describeRepositoryOperation(paused)?.canContinue).toBe(false)
    expect(describeRepositoryOperation(paused)?.canAbort).toBe(true)
    expect(describeRepositoryOperation({ ...paused, conflictCount: 0 })?.canContinue).toBe(true)
    expect(describeRepositoryOperation({ ...paused, conflictCount: 0, cherryPickConflictReady: false })?.canContinue).toBe(false)
    expect(describeRepositoryOperation({ ...paused, cherryPickPending: true })?.canAbort).toBe(false)
    expect(describeRepositoryOperation({ ...paused, cherryPickReady: false })?.canAbort).toBe(false)
  })

  it('counts unmerged working-tree paths without offering Continue or Abort', () => {
    const entries = [clean, unmerged]
    const operation = describeRepositoryOperation(input({ statusEntries: entries }))
    expect(operation).toEqual({ kind: 'workingTree', label: REPOSITORY_HEADER_COPY.workingTree, conflicts: 1, canContinue: false, canAbort: false })
  })
})
