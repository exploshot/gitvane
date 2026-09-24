import { defineStore } from 'pinia'

import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { commands } from '@/types/generated/bindings'
import type { BranchIntegrationCandidate, BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationPreview, BranchRef } from '@/types/generated/bindings'

interface Choice {
  preview: BranchIntegrationPreview
  candidate: BranchIntegrationCandidate
}

interface BranchIntegrationState {
  dragging: BranchRef | null
  preview: BranchIntegrationPreview | null
  choice: Choice | null
  showMenu: boolean
  outcome: BranchIntegrationOutcome | null
  pending: boolean
  error: string | null
  generation: number
  repositoryPath: string | null
}

function defaultOperation(choice: Choice, setting: 'fastForwardOrMerge' | 'merge' | 'rebase'): BranchIntegrationOperation {
  if (setting === 'rebase') return 'rebase'
  if (setting === 'merge') return 'merge'
  return choice.candidate.fastForward ? 'fastForward' : 'merge'
}

export const useBranchIntegrationStore = defineStore('branchIntegration', {
  state: (): BranchIntegrationState => ({
    dragging: null, preview: null, choice: null, showMenu: false, outcome: null,
    pending: false, error: null, generation: 0, repositoryPath: null,
  }),
  getters: {
    selectedOperation(state): BranchIntegrationOperation | null {
      if (state.choice === null) return null
      return defaultOperation(state.choice, useSettingsStore().settings.branchIntegration.defaultOperation)
    },
  },
  actions: {
    async start(branch: BranchRef): Promise<void> {
      const repository = useRepositoryStore()
      const repoPath = repository.repoPath
      if (branch.kind !== 'localBranch' || repoPath === null || this.pending) return
      const generation = ++this.generation
      this.repositoryPath = repoPath
      this.dragging = branch
      this.preview = null
      this.choice = null
      this.showMenu = false
      this.error = null
      try {
        const result = await commands.previewBranchIntegration(repoPath, branch.fullName)
        if (generation !== this.generation || this.dragging?.fullName !== branch.fullName || repository.repoPath !== repoPath) return
        if (result.status === 'error') this.error = `${BRANCH_INTEGRATION_COPY.previewFailed} ${result.error.message}`
        else if (result.data.sourceOid !== branch.targetSha) this.error = BRANCH_INTEGRATION_COPY.sourceMoved
        else this.preview = result.data
      } catch (reason: unknown) {
        if (generation === this.generation) this.error = `${BRANCH_INTEGRATION_COPY.previewFailed} ${reason instanceof Error ? reason.message : String(reason)}`
      }
    },
    end(): void {
      ++this.generation
      this.dragging = null
      this.preview = null
    },
    candidate(targetRef: string): BranchIntegrationCandidate | null {
      return this.dragging === null ? null : this.preview?.candidates.find(candidate => candidate.targetRef === targetRef) ?? null
    },
    validTarget(targetRef: string): boolean {
      const candidate = this.candidate(targetRef)
      return candidate !== null && candidate.blockedReason === null
    },
    async drop(targetRef: string): Promise<void> {
      const candidate = this.candidate(targetRef)
      const preview = this.preview
      if (candidate === null || preview === null) return
      if (candidate.blockedReason !== null) {
        this.error = candidate.blockedReason
        this.end()
        return
      }
      this.choice = { candidate, preview }
      this.end()
      this.showMenu = useSettingsStore().settings.branchIntegration.showChoiceMenu
      if (!this.showMenu) {
        await this.run(defaultOperation(this.choice, useSettingsStore().settings.branchIntegration.defaultOperation))
      }
    },
    cancel(): void { this.choice = null; this.showMenu = false },
    dismiss(): void { this.outcome = null; this.error = null },
    async run(operation: BranchIntegrationOperation): Promise<void> {
      const choice = this.choice
      const repoPath = this.repositoryPath
      const repository = useRepositoryStore()
      if (choice === null || repoPath === null || repository.repoPath !== repoPath || this.pending) return
      const unavailable = choice.candidate.blockedReason
        ?? (operation === 'fastForward' && !choice.candidate.fastForward ? BRANCH_INTEGRATION_COPY.fastForwardUnavailable : null)
        ?? (operation === 'rebase' ? choice.candidate.rebaseReason : null)
      if (unavailable !== null) {
        this.error = unavailable
        if (!this.showMenu) this.choice = null
        return
      }
      this.pending = true
      this.error = null
      try {
        const result = await commands.integrateBranches(repoPath, {
          sourceRef: choice.preview.sourceRef,
          targetRef: choice.candidate.targetRef,
          expectedSourceOid: choice.preview.sourceOid,
          expectedTargetOid: choice.candidate.targetOid,
          operation,
        })
        if (repository.repoPath !== repoPath) return
        if (result.status === 'error') this.error = `${BRANCH_INTEGRATION_COPY.operationFailed} ${result.error.message}`
        else {
          this.outcome = result.data
          this.choice = null
          await repository.refreshRepository()
        }
      } catch (reason: unknown) {
        this.error = `${BRANCH_INTEGRATION_COPY.operationFailed} ${reason instanceof Error ? reason.message : String(reason)}`
      } finally {
        if (!this.showMenu && this.error !== null) this.choice = null
        this.pending = false
      }
    },
  },
})
