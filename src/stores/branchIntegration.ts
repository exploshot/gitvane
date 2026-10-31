import { defineStore } from 'pinia'

import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { isRepositoryChangeCode, isRepositoryUnavailableCode, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { BRANCH_INTEGRATION_COMMIT_PAGE_SIZE, BRANCH_INTEGRATION_COPY, BRANCH_INTEGRATION_RECOVERY_RETRY_MS, branchIntegrationReason } from '@/constants/branchIntegration'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import type { BranchIntegrationCandidate, BranchIntegrationDefault, BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest, BranchIntegrationSession, BranchRef, IpcError, RebasePause, Result } from '@/types/generated/bindings'

interface Choice {
  preview: BranchIntegrationPreview
  candidate: BranchIntegrationCandidate
  requestedOperation?: BranchIntegrationOperation
}

type BranchIntegrationFailureOperation = 'preview' | 'drop' | 'choose' | 'run' | 'continue-merge'
  | 'continue-rebase' | 'abort-rebase' | 'abort-merge' | 'undo'

function branchIntegrationFailureKey(repoPath: string | null, operation: BranchIntegrationFailureOperation,
  subject: string): string {
  return JSON.stringify([repoPath, operation, subject])
}

interface BranchIntegrationState {
  dragging: BranchRef | null
  preview: BranchIntegrationPreview | null
  choice: Choice | null
  showMenu: boolean
  outcome: BranchIntegrationOutcome | null
  pending: boolean
  error: string | null
  recoveryUnavailable: 'remoteRepository' | null
  generation: number
  repositoryPath: string | null
  sessions: BranchIntegrationSession[]
  recoveryGeneration: number
  mergeRequest: BranchIntegrationRequest | null
  mergeWorktreePath: string | null
  rebaseRequest: BranchIntegrationRequest | null
  rebaseSourceWorktreePath: string | null
  rebasePause: RebasePause | null
  movedRequest: BranchIntegrationRequest | null
  movedCommitIds: string[]
  movedCommitCount: number
  loadingCommits: boolean
  loadingCommitsSequence: number
  movedTaskIdentityKeys: string[]
}

export function branchIntegrationMovedCommitTaskKey(repoPath: string, request: BranchIntegrationRequest, offset: number): string {
  return JSON.stringify([repoPath, request, offset])
}

async function recoverSessions(repoPath: string): Promise<Result<BranchIntegrationSession[], IpcError>> {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const result = await commands.listBranchIntegrationSessions(repoPath)
      if (result.status !== 'error' || !isTransientBusy(result.error)
        || attempt >= TRANSIENT_READ_RETRY.attempts) return result
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || attempt >= TRANSIENT_READ_RETRY.attempts) throw reason
    }
    await new Promise<void>(resolve => setTimeout(resolve,
      TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)))
  }
}

function clearMovedCommitTasks(identityKeys: string[]): void {
  const tasks = useBackgroundTasksStore()
  for (const identityKey of identityKeys) tasks.abandonOwner(identityKey, ['branch-integration-page'])
}

function defaultOperation(choice: Choice, setting: BranchIntegrationDefault): BranchIntegrationOperation {
  if (setting === 'rebase') return 'rebase'
  if (setting === 'merge') return 'merge'
  return choice.candidate.fastForward ? 'fastForward' : 'merge'
}

function refreshAfterOperation(): void {
  const repository = useRepositoryStore()
  repository.cancelRepositoryRefresh()
  void repository.refreshRepository()
}

export const useBranchIntegrationStore = defineStore('branchIntegration', {
  state: (): BranchIntegrationState => ({
    dragging: null, preview: null, choice: null, showMenu: false, outcome: null,
    pending: false, error: null, recoveryUnavailable: null, generation: 0, repositoryPath: null,
    sessions: [], recoveryGeneration: 0,
    mergeRequest: null, mergeWorktreePath: null,
    rebaseRequest: null, rebaseSourceWorktreePath: null, rebasePause: null,
    movedRequest: null, movedCommitIds: [], movedCommitCount: 0, loadingCommits: false,
    loadingCommitsSequence: 0, movedTaskIdentityKeys: [],
  }),
  getters: {
    selectedOperation(state): BranchIntegrationOperation | null {
      if (state.choice === null) return null
      return state.choice.requestedOperation ?? defaultOperation(state.choice, useSettingsStore().settings.branchIntegration.defaultOperation)
    },
  },
  actions: {
    publishFailure(message: string | null, operation: BranchIntegrationFailureOperation = 'run', subject = ''): void {
      this.error = message
      if (message !== null) useMessagesStore().add({
        key: branchIntegrationFailureKey(this.repositoryPath, operation, subject),
        severity: 'error', source: BRANCH_INTEGRATION_COPY.resultTitle, text: message })
    },
    dismissFailure(operation: BranchIntegrationFailureOperation, subject: string): void {
      useMessagesStore().dismissKey(branchIntegrationFailureKey(this.repositoryPath, operation, subject))
    },
    recordOutcome(outcome: BranchIntegrationOutcome): void {
      this.outcome = outcome
      if (outcome.kind === 'applied') {
        const message = BRANCH_INTEGRATION_COPY.applied(outcome.operation, outcome.movedCommits, outcome.branchRef)
        useMessagesStore().add({ key: `branch-integration:${outcome.resultOid}`,
          severity: 'info', source: BRANCH_INTEGRATION_COPY.resultTitle, text: message })
      } else if (outcome.kind === 'conflicted') {
        useMessagesStore().add({ key: `branch-integration-conflict:${outcome.worktreePath}`,
          severity: 'warning', source: BRANCH_INTEGRATION_COPY.resultTitle,
          text: BRANCH_INTEGRATION_COPY.conflicted })
      }
    },
    selectSession(index: number): BranchIntegrationSession | null {
      const session = this.sessions[index]
      if (session === undefined || session.unavailableReason != null) return null
      this.mergeRequest = session.request.operation === 'merge' ? session.request : null
      this.mergeWorktreePath = session.request.operation === 'merge' ? session.worktreePath : null
      this.rebaseRequest = session.request.operation === 'rebase' ? session.request : null
      this.rebaseSourceWorktreePath = session.request.operation === 'rebase' ? session.sourceWorktreePath : null
      this.rebasePause = session.request.operation === 'rebase' ? session.pause : null
      return session
    },
    async recover(repoPath: string | null): Promise<void> {
      const generation = ++this.recoveryGeneration
      const retry = (): void => {
        setTimeout(() => {
          if (generation === this.recoveryGeneration && useRepositoryStore().repoPath === repoPath) {
            void this.recover(repoPath)
          }
        }, BRANCH_INTEGRATION_RECOVERY_RETRY_MS)
      }
      this.recoveryUnavailable = null
      if (this.repositoryPath !== repoPath) {
        clearMovedCommitTasks(this.movedTaskIdentityKeys)
        this.movedTaskIdentityKeys = []
        this.loadingCommits = false
        this.choice = null
        this.showMenu = false
        this.outcome = null
        this.error = null
        this.movedRequest = null
        this.movedCommitIds = []
        this.movedCommitCount = 0
      }
      this.repositoryPath = repoPath
      this.sessions = []
      this.mergeRequest = null
      this.mergeWorktreePath = null
      this.rebaseRequest = null
      this.rebaseSourceWorktreePath = null
      this.rebasePause = null
      if (repoPath === null) return
      if (isRemoteRepository(repoPath)) {
        this.recoveryUnavailable = 'remoteRepository'
        useMessagesStore().add({ key: `branch-integration-recovery:${repoPath}`,
          identity: { kind: 'branch-integration-recovery', subject: repoPath },
          severity: 'warning', source: BRANCH_INTEGRATION_COPY.recoveryFailed,
          text: BRANCH_INTEGRATION_COPY.recoveryRemoteUnavailable })
        return
      }
      try {
        const result = await recoverSessions(repoPath)
        if (generation !== this.recoveryGeneration || useRepositoryStore().repoPath !== repoPath) return
        if (result.status === 'error') {
          const shouldRetry = isNonFailureOperation(result.error) || isTransientBusy(result.error)
            || isRepositoryChangeCode(result.error.code)
          if (shouldRetry || isRepositoryUnavailableCode(result.error.code)) {
            useMessagesStore().dismissKey(`branch-integration-recovery:${repoPath}`)
            if (shouldRetry) retry()
            return
          }
          useMessagesStore().add({ key: `branch-integration-recovery:${repoPath}`, severity: 'error',
            source: BRANCH_INTEGRATION_COPY.resultTitle, text: BRANCH_INTEGRATION_COPY.recoveryFailed,
            detail: result.error.message === BRANCH_INTEGRATION_COPY.recoveryFailed ? undefined : result.error.message })
          return
        }
        this.sessions = result.data
        useMessagesStore().dismissKey(`branch-integration-recovery:${repoPath}`)
        const availableIndex = result.data.findIndex(session => session.unavailableReason == null)
        if (availableIndex !== -1) this.selectSession(availableIndex)
      } catch (reason: unknown) {
        if (generation === this.recoveryGeneration && useRepositoryStore().repoPath === repoPath) {
          const code = ipcErrorCode(reason)
          const shouldRetry = isNonFailureOperation(reason) || isTransientBusy(reason)
            || isRepositoryChangeCode(code)
          if (shouldRetry || isRepositoryUnavailableCode(code ?? '')) {
            useMessagesStore().dismissKey(`branch-integration-recovery:${repoPath}`)
            if (shouldRetry) retry()
            return
          }
          const detail = errorMessage(reason, String(reason))
          useMessagesStore().add({ key: `branch-integration-recovery:${repoPath}`, severity: 'error',
            source: BRANCH_INTEGRATION_COPY.resultTitle, text: BRANCH_INTEGRATION_COPY.recoveryFailed,
            detail: detail === BRANCH_INTEGRATION_COPY.recoveryFailed ? undefined : detail })
        }
      }
    },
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
        if (result.status === 'error') this.publishFailure(`${BRANCH_INTEGRATION_COPY.previewFailed} ${result.error.message}`, 'preview', branch.fullName)
        else if (result.data.sourceOid !== branch.targetSha) this.publishFailure(BRANCH_INTEGRATION_COPY.sourceMoved, 'preview', branch.fullName)
        else {
          this.preview = result.data
          this.dismissFailure('preview', branch.fullName)
        }
      } catch (reason: unknown) {
        if (generation === this.generation) this.publishFailure(`${BRANCH_INTEGRATION_COPY.previewFailed} ${errorMessage(reason, String(reason))}`, 'preview', branch.fullName)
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
    targetReason(targetRef: string): string | null {
      const candidate = this.candidate(targetRef)
      if (candidate === null || this.validTarget(targetRef)) return null
      const settings = useSettingsStore().settings.branchIntegration
      const reason = settings.showChoiceMenu || settings.defaultOperation !== 'rebase'
        ? candidate.blockedReason : candidate.rebaseReason
      return reason === null ? BRANCH_INTEGRATION_COPY.targetUnavailable : branchIntegrationReason(reason)
    },
    validTarget(targetRef: string): boolean {
      const candidate = this.candidate(targetRef)
      if (candidate === null) return false
      const settings = useSettingsStore().settings.branchIntegration
      if (settings.showChoiceMenu) return candidate.blockedReason === null || candidate.rebaseReason === null
      const preview = this.preview
      if (preview === null) return false
      const operation = defaultOperation({ candidate, preview }, settings.defaultOperation)
      return operation === 'rebase' ? candidate.rebaseReason === null : candidate.blockedReason === null
    },
    async drop(targetRef: string): Promise<void> {
      const candidate = this.candidate(targetRef)
      const preview = this.preview
      if (candidate === null || preview === null) return
      const settings = useSettingsStore().settings.branchIntegration
      const selected = defaultOperation({ candidate, preview }, settings.defaultOperation)
      if (!this.validTarget(targetRef)) {
        this.publishFailure(this.targetReason(targetRef), 'drop', targetRef)
        this.end()
        return
      }
      this.choice = { candidate, preview }
      this.dismissFailure('drop', targetRef)
      clearMovedCommitTasks(this.movedTaskIdentityKeys)
      this.movedTaskIdentityKeys = []
      this.loadingCommits = false
      this.movedRequest = {
        sourceRef: preview.sourceRef,
        targetRef: candidate.targetRef,
        expectedSourceOid: preview.sourceOid,
        expectedTargetOid: candidate.targetOid,
        operation: selected,
      }
      this.movedCommitIds = candidate.movedCommitIds
      this.movedCommitCount = candidate.sourceCommitCount
      this.end()
      this.showMenu = settings.showChoiceMenu
      if (!this.showMenu) {
        await this.run(selected)
      }
    },
    async choose(source: BranchRef, targetRef: string, operation: BranchIntegrationOperation): Promise<void> {
      if (this.pending || source.kind !== 'localBranch') return
      await this.start(source)
      const preview = this.preview
      if (this.dragging?.fullName !== source.fullName) return
      const candidate = preview?.candidates.find(item => item.targetRef === targetRef)
      if (preview === null) { this.end(); return }
      if (candidate === undefined) {
        this.publishFailure(BRANCH_INTEGRATION_COPY.targetUnavailable, 'choose', targetRef)
        this.end()
        return
      }
      const block = operation === 'rebase' ? candidate.rebaseReason : candidate.blockedReason
      if (block !== null) {
        this.publishFailure(branchIntegrationReason(block), 'choose', targetRef)
        this.end()
        return
      }
      this.choice = { candidate, preview, requestedOperation: operation }
      this.dismissFailure('choose', targetRef)
      clearMovedCommitTasks(this.movedTaskIdentityKeys)
      this.movedTaskIdentityKeys = []
      this.loadingCommits = false
      this.movedRequest = {
        sourceRef: preview.sourceRef, targetRef: candidate.targetRef,
        expectedSourceOid: preview.sourceOid, expectedTargetOid: candidate.targetOid,
        operation,
      }
      this.movedCommitIds = candidate.movedCommitIds
      this.movedCommitCount = candidate.sourceCommitCount
      this.end()
      this.showMenu = true
    },
    cancel(): void {
      clearMovedCommitTasks(this.movedTaskIdentityKeys)
      this.movedTaskIdentityKeys = []
      this.loadingCommits = false
      this.choice = null
      this.showMenu = false
      this.movedRequest = null
    },
    dismiss(): void { this.outcome = null; this.publishFailure(null) },
    async run(operation: BranchIntegrationOperation): Promise<void> {
      const choice = this.choice
      const repoPath = this.repositoryPath
      const repository = useRepositoryStore()
      if (choice === null || repoPath === null || repository.repoPath !== repoPath || this.pending) return
      const block = operation === 'rebase' ? choice.candidate.rebaseReason : choice.candidate.blockedReason
      const unavailable = block === null
        ? operation === 'fastForward' && !choice.candidate.fastForward
          ? BRANCH_INTEGRATION_COPY.fastForwardUnavailable(choice.preview.sourceRef, choice.candidate.targetRef)
          : null
        : branchIntegrationReason(block)
      if (unavailable !== null) {
        this.publishFailure(unavailable, 'run', JSON.stringify([choice.preview.sourceRef, choice.candidate.targetRef, operation]))
        if (!this.showMenu) this.choice = null
        return
      }
      this.pending = true
      this.error = null
      const request: BranchIntegrationRequest = {
        sourceRef: choice.preview.sourceRef,
        targetRef: choice.candidate.targetRef,
        expectedSourceOid: choice.preview.sourceOid,
        expectedTargetOid: choice.candidate.targetOid,
        operation,
      }
      try {
        const result = await commands.integrateBranches(repoPath, request)
        if (repository.repoPath !== repoPath) return
        if (result.status === 'error') this.publishFailure(`${BRANCH_INTEGRATION_COPY.operationFailed} ${result.error.message}`, 'run', JSON.stringify([request.sourceRef, request.targetRef, operation]))
        else {
          this.recordOutcome(result.data)
          this.dismissFailure('run', JSON.stringify([request.sourceRef, request.targetRef, operation]))
          this.choice = null
          if (result.data.kind === 'applied') {
            clearMovedCommitTasks(this.movedTaskIdentityKeys)
            this.movedTaskIdentityKeys = []
            this.loadingCommits = false
            this.movedRequest = request
            this.movedCommitIds = result.data.movedCommitIds
            this.movedCommitCount = result.data.movedCommits
          }
          this.mergeRequest = result.data.kind === 'conflicted' && operation === 'merge' ? request : null
          this.mergeWorktreePath = result.data.kind === 'conflicted' && operation === 'merge' ? result.data.worktreePath : null
          this.rebaseRequest = result.data.kind === 'conflicted' && operation === 'rebase' ? request : null
          this.rebaseSourceWorktreePath = result.data.kind === 'conflicted' && operation === 'rebase' ? result.data.sourceWorktreePath : null
          this.rebasePause = result.data.kind === 'conflicted' && operation === 'rebase' ? result.data.pause : null
          refreshAfterOperation()
        }
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.operationFailed} ${errorMessage(reason, String(reason))}`, 'run', JSON.stringify([request.sourceRef, request.targetRef, operation]))
      } finally {
        if (!this.showMenu && this.error !== null) this.choice = null
        this.pending = false
      }
    },
    async loadMoreCommits(): Promise<void> {
      const request = this.movedRequest
      const repoPath = this.repositoryPath
      if (request === null || repoPath === null || this.loadingCommits || this.movedCommitIds.length >= this.movedCommitCount
        || useRepositoryStore().repoPath !== repoPath) return
      const offset = this.movedCommitIds.length
      const identityKey = branchIntegrationMovedCommitTaskKey(repoPath, request, offset)
      const subject = `${request.sourceRef} → ${request.targetRef}`
      const sequence = ++this.loadingCommitsSequence
      this.loadingCommits = true
      this.movedTaskIdentityKeys = [...this.movedTaskIdentityKeys, identityKey]
      this.error = null
      try {
        const page = await useBackgroundTasksStore().track({
          phase: 'running', kind: 'branch-integration-page', repoPath, subject, identityKey,
        }, async () => {
          try {
            const result = await commands.listBranchIntegrationMovedCommits(repoPath, request.expectedSourceOid,
              request.expectedTargetOid, offset, BRANCH_INTEGRATION_COMMIT_PAGE_SIZE)
            if (result.status === 'error') return { ids: null, message: `${BRANCH_INTEGRATION_COPY.commitListFailed} ${result.error.message}` }
            if (result.data.length === 0) return { ids: null, message: BRANCH_INTEGRATION_COPY.commitListFailed }
            return { ids: result.data, message: null }
          } catch (reason: unknown) {
            return { ids: null, message: `${BRANCH_INTEGRATION_COPY.commitListFailed} ${errorMessage(reason, String(reason))}` }
          }
        }, {
          retainCompleted: true,
          outcome: result => {
            if (!this.isCurrentMovedCommitPage(repoPath, request, offset)) return { kind: 'abandoned' }
            return result.message === null ? { kind: 'settled' } : { kind: 'failed', message: result.message }
          },
          retry: {
            available: () => this.isCurrentMovedCommitPage(repoPath, request, offset) && !this.loadingCommits,
            run: () => { void this.loadMoreCommits() },
          },
        })
        if (!this.isCurrentMovedCommitPage(repoPath, request, offset)) return
        if (page.message !== null) this.error = page.message
        else if (page.ids !== null) this.movedCommitIds = [...this.movedCommitIds, ...page.ids]
      } finally {
        if (this.loadingCommitsSequence === sequence) {
          this.loadingCommits = false
        }
      }
    },
    isCurrentMovedCommitPage(repoPath: string, request: BranchIntegrationRequest, offset: number): boolean {
      return this.repositoryPath === repoPath && this.movedRequest === request
        && this.movedCommitIds.length === offset && useRepositoryStore().repoPath === repoPath
    },
    async continueMerge(): Promise<boolean> {
      const repoPath = this.repositoryPath
      const worktreePath = this.mergeWorktreePath
      const request = this.mergeRequest
      if (repoPath === null || worktreePath === null || request === null || this.pending || useRepositoryStore().repoPath !== repoPath) return false
      this.pending = true
      this.error = null
      try {
        const result = await commands.continueBranchIntegrationMerge(repoPath, worktreePath, request)
        if (result.status === 'error') {
          this.publishFailure(`${BRANCH_INTEGRATION_COPY.continueFailed} ${result.error.message}`, 'continue-merge', worktreePath)
          return false
        }
        this.recordOutcome(result.data)
        this.dismissFailure('continue-merge', worktreePath)
        useMessagesStore().dismissKey(`branch-integration-conflict:${worktreePath}`)
        if (result.data.kind === 'applied') {
          this.movedCommitIds = result.data.movedCommitIds
          this.movedCommitCount = result.data.movedCommits
        }
        this.mergeRequest = null
        this.mergeWorktreePath = null
        this.sessions = this.sessions.filter(session => session.worktreePath !== worktreePath)
        refreshAfterOperation()
        return true
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.continueFailed} ${errorMessage(reason, String(reason))}`, 'continue-merge', worktreePath)
        return false
      } finally {
        this.pending = false
      }
    },
    async continueRebase(): Promise<BranchIntegrationOutcome | null> {
      const repoPath = this.repositoryPath
      const sourcePath = this.rebaseSourceWorktreePath
      const request = this.rebaseRequest
      const pause = this.rebasePause
      if (repoPath === null || sourcePath === null || request === null || pause === null || this.pending
        || useRepositoryStore().repoPath !== repoPath) return null
      this.pending = true
      this.error = null
      try {
        const result = await commands.continueBranchIntegrationRebase(repoPath, sourcePath, request, pause)
        if (result.status === 'error') {
          this.publishFailure(`${BRANCH_INTEGRATION_COPY.continueRebaseFailed} ${result.error.message}`, 'continue-rebase', sourcePath)
          return null
        }
        const previousConflictPath = this.outcome?.kind === 'conflicted' ? this.outcome.worktreePath : null
        this.recordOutcome(result.data)
        this.dismissFailure('continue-rebase', sourcePath)
        if (previousConflictPath !== null && result.data.kind !== 'conflicted') {
          useMessagesStore().dismissKey(`branch-integration-conflict:${previousConflictPath}`)
        }
        if (result.data.kind === 'conflicted') {
          const nextPause = result.data
          this.rebasePause = nextPause.pause
          this.rebaseSourceWorktreePath = nextPause.sourceWorktreePath
          this.sessions = this.sessions.map(session => session.request.operation === 'rebase' && session.sourceWorktreePath === sourcePath
            ? { ...session, worktreePath: nextPause.worktreePath, sourceWorktreePath: nextPause.sourceWorktreePath, pause: nextPause.pause }
            : session)
        } else {
          this.rebaseRequest = null
          this.rebaseSourceWorktreePath = null
          this.rebasePause = null
          this.sessions = this.sessions.filter(session => session.sourceWorktreePath !== sourcePath)
          if (result.data.kind === 'applied') {
            this.movedCommitIds = result.data.movedCommitIds
            this.movedCommitCount = result.data.movedCommits
          }
        }
        refreshAfterOperation()
        return result.data
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.continueRebaseFailed} ${errorMessage(reason, String(reason))}`, 'continue-rebase', sourcePath)
        return null
      } finally {
        this.pending = false
      }
    },
    async abortRebase(): Promise<boolean> {
      const repoPath = this.repositoryPath
      const sourcePath = this.rebaseSourceWorktreePath
      const request = this.rebaseRequest
      const pause = this.rebasePause
      if (repoPath === null || sourcePath === null || request === null || pause === null || this.pending
        || useRepositoryStore().repoPath !== repoPath) return false
      this.pending = true
      this.error = null
      try {
        const result = await commands.abortBranchIntegrationRebase(repoPath, sourcePath, request, pause)
        if (result.status === 'error') {
          this.publishFailure(`${BRANCH_INTEGRATION_COPY.abortRebaseFailed} ${result.error.message}`, 'abort-rebase', sourcePath)
          return false
        }
        const previousConflictPath = this.outcome?.kind === 'conflicted' ? this.outcome.worktreePath : null
        this.rebaseRequest = null
        this.rebaseSourceWorktreePath = null
        this.rebasePause = null
        this.sessions = this.sessions.filter(session => session.sourceWorktreePath !== sourcePath)
        this.outcome = null
        this.dismissFailure('abort-rebase', sourcePath)
        if (previousConflictPath !== null) useMessagesStore().dismissKey(`branch-integration-conflict:${previousConflictPath}`)
        refreshAfterOperation()
        return true
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.abortRebaseFailed} ${errorMessage(reason, String(reason))}`, 'abort-rebase', sourcePath)
        return false
      } finally {
        this.pending = false
      }
    },
    async abortMerge(): Promise<boolean> {
      const repoPath = this.repositoryPath
      const worktreePath = this.mergeWorktreePath
      const request = this.mergeRequest
      if (repoPath === null || worktreePath === null || request === null || this.pending || useRepositoryStore().repoPath !== repoPath) return false
      this.pending = true
      this.error = null
      try {
        const result = await commands.abortBranchIntegrationMerge(repoPath, worktreePath, request)
        if (result.status === 'error') {
          this.publishFailure(`${BRANCH_INTEGRATION_COPY.abortFailed} ${result.error.message}`, 'abort-merge', worktreePath)
          return false
        }
        this.mergeRequest = null
        this.mergeWorktreePath = null
        this.sessions = this.sessions.filter(session => session.worktreePath !== worktreePath)
        this.outcome = null
        this.dismissFailure('abort-merge', worktreePath)
        useMessagesStore().dismissKey(`branch-integration-conflict:${worktreePath}`)
        refreshAfterOperation()
        return true
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.abortFailed} ${errorMessage(reason, String(reason))}`, 'abort-merge', worktreePath)
        return false
      } finally {
        this.pending = false
      }
    },
    async undo(): Promise<void> {
      const outcome = this.outcome
      const repoPath = this.repositoryPath
      if (outcome?.kind !== 'applied' || repoPath === null || this.pending || useRepositoryStore().repoPath !== repoPath) return
      this.pending = true
      this.error = null
      try {
        const result = await commands.undoBranchIntegration(repoPath, outcome.branchRef, outcome.resultOid, outcome.previousOid)
        if (result.status === 'error') this.publishFailure(`${BRANCH_INTEGRATION_COPY.undoFailed} ${result.error.message}`, 'undo', outcome.resultOid)
        else {
          this.recordOutcome(result.data)
          this.dismissFailure('undo', outcome.resultOid)
          clearMovedCommitTasks(this.movedTaskIdentityKeys)
          this.movedTaskIdentityKeys = []
          this.loadingCommits = false
          this.movedRequest = null
          refreshAfterOperation()
        }
      } catch (reason: unknown) {
        this.publishFailure(`${BRANCH_INTEGRATION_COPY.undoFailed} ${errorMessage(reason, String(reason))}`, 'undo', outcome.resultOid)
      } finally {
        this.pending = false
      }
    },
  },
})
