import { defineStore } from 'pinia'

import {
  foreignDetectionDigest,
  isStackBackupRestore,
  isStackImportPreview,
  isStackList,
  isStackMergeDetection,
  isStackOperation,
  isStackOperationList,
  isStackPreview,
  stackUpstreamMergeProbeDigest,
  stackUpstreamMergeProbes,
  stackUpstreamMergeUnresolvedEdgeCount,
  unwiredForeignStackSource,
} from '@/composables/useStackPlan'
import type {
  ForeignStackDetection,
  StackForeignStackSource,
  StackUpstreamMergeProbe,
} from '@/composables/useStackPlan'
import {
  STACK_COPY,
  STACK_FIRST_JOB_SEQUENCE,
  STACK_JOB_RESTACK_PREFIX,
  STACK_JOB_RESTORE_PREFIX,
  STACK_JOB_SEQUENCE_STEP,
  STACK_REFUSAL_COPY,
  STACK_UPSTREAM_MERGE_SCAN_LIMIT,
} from '@/constants/stacks'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
import type {
  ForeignStackTool,
  IpcError,
  JobId,
  Stack,
  StackBackupRestore,
  StackEdge,
  StackId,
  StackImportPreview,
  StackMergeDetection,
  StackMergeProviderHint,
  StackOperation,
  StackPause,
  StackPreview,
} from '@/types/generated/bindings'

export type StackLoadState = 'idle' | 'loading' | 'ready' | 'error'
export type StackImportRollback = 'none' | 'rolledBack' | 'rollbackFailed'

const DEFAULT_MERGE_PROVIDER_HINT: StackMergeProviderHint = 'unknown'

interface UpstreamMergeBanner {
  stackId: string
  edge: StackEdge
  newBaseBranch: string
  detection: StackMergeDetection
}

interface StackRepoState {
  loadState: StackLoadState
  stacks: Stack[]
  loadError: IpcError | null
  selectedStackId: string | null

  previewState: StackLoadState
  preview: StackPreview | null
  previewError: IpcError | null

  applyBusy: boolean
  applyError: IpcError | null

  operation: StackOperation | null
  operationBusy: boolean
  operationError: IpcError | null
  selectedPauseBranch: string | null

  restoreBusy: boolean
  restoreError: IpcError | null
  restore: StackBackupRestore | null

  recoveryLoadState: StackLoadState
  recoveryError: IpcError | null
  incompleteOperations: StackOperation[]
  recoverableOperations: StackOperation[]

  upstreamMergeBanner: UpstreamMergeBanner | null
  upstreamMergeError: IpcError | null
  upstreamMergeChecked: Set<string>
  upstreamMergeScanIncomplete: boolean

  importDetection: ForeignStackDetection
  importDismissed: boolean
  dismissedImportDigest: string | null
  importReoffered: boolean
  importBusy: boolean
  importError: IpcError | null
  importRollback: StackImportRollback
  showHandoffNotice: boolean
  handoffTool: ForeignStackTool | null
}

function initialRepoState(): StackRepoState {
  return {
    loadState: 'idle', stacks: [], loadError: null, selectedStackId: null,
    previewState: 'idle', preview: null, previewError: null,
    applyBusy: false, applyError: null,
    operation: null, operationBusy: false, operationError: null, selectedPauseBranch: null,
    restoreBusy: false, restoreError: null, restore: null,
    recoveryLoadState: 'idle', recoveryError: null, incompleteOperations: [], recoverableOperations: [],
    upstreamMergeBanner: null, upstreamMergeError: null, upstreamMergeChecked: new Set<string>(),
    upstreamMergeScanIncomplete: false,
    importDetection: { kind: 'none' }, importDismissed: false, dismissedImportDigest: null,
    importReoffered: false, importBusy: false, importError: null, importRollback: 'none',
    showHandoffNotice: false, handoffTool: null,
  }
}

function rejectedIpcError(reason: unknown): IpcError {
  if (reason instanceof Error) return { code: 'ipc', message: reason.message }
  return { code: 'ipc', message: STACK_COPY.ipcFailed }
}

function malformedPayloadError(): IpcError {
  return { code: 'validation', message: STACK_COPY.ipcFailed }
}

export function stackRefusalMessage(error: IpcError): string {
  if (error.refusal?.kind !== 'stack') return error.message
  return STACK_REFUSAL_COPY[error.refusal.reason] ?? STACK_COPY.refusalFallback
}

function isRestackPreviewStaleRefusal(error: IpcError): boolean {
  return error.refusal?.kind === 'stack' && error.refusal.reason === 'restackPreviewStale'
}

function newJobId(prefix: string): JobId {
  return { queryKey: `${prefix}${crypto.randomUUID()}`, sequence: STACK_FIRST_JOB_SEQUENCE + STACK_JOB_SEQUENCE_STEP }
}

interface StackStoreState {
  repos: Record<string, StackRepoState>
  generations: Record<string, number>
  previewGenerations: Record<string, number>
}

export const useStacksStore = defineStore('stacks', {
  state: (): StackStoreState => ({ repos: {}, generations: {}, previewGenerations: {} }),
  getters: {
    stateFor(state) {
      return (repoPath: string | null): StackRepoState => (repoPath === null ? initialRepoState() : state.repos[repoPath] ?? initialRepoState())
    },
    selectedStack(state) {
      return (repoPath: string | null): Stack | null => {
        if (repoPath === null) return null
        const repoState = state.repos[repoPath]
        if (repoState === undefined || repoState.selectedStackId === null) return null
        return repoState.stacks.find((stack) => stack.id === repoState.selectedStackId) ?? null
      }
    },
    pausesFor() {
      return (operation: StackOperation | null): StackPause[] =>
        operation !== null && operation.state.kind === 'paused' ? operation.state.pauses : []
    },
  },
  actions: {
    repoState(repoPath: string): StackRepoState {
      const existing = this.repos[repoPath]
      if (existing !== undefined) return existing
      this.repos[repoPath] = initialRepoState()
      return this.repos[repoPath]
    },
    async afterMutation(repoPath: string): Promise<void> {
      this.repoState(repoPath).upstreamMergeChecked.clear()
      const repository = useRepositoryStore()
      const tabId = Object.keys(repository.tabStates).find((candidate) => repository.tabStates[candidate].repoPath === repoPath) ?? null
      await repository.refreshRepository(tabId)
    },
    selectStack(repoPath: string, stackId: string | null): void {
      const state = this.repoState(repoPath)
      state.selectedStackId = stackId
      state.preview = null
      state.previewState = 'idle'
      state.previewError = null
      state.restore = null
      state.restoreError = null
      this.previewGenerations[repoPath] = (this.previewGenerations[repoPath] ?? 0) + 1
    },
    async load(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      const generation = (this.generations[repoPath] ?? 0) + 1
      this.generations[repoPath] = generation
      state.loadState = 'loading'
      state.loadError = null
      try {
        const result = await commands.listStacksForRepository(repoPath)
        if (this.generations[repoPath] !== generation) return
        if (result.status === 'error') {
          state.loadError = result.error
          state.loadState = 'error'
          return
        }
        if (!isStackList(result.data)) {
          state.loadError = malformedPayloadError()
          state.loadState = 'error'
          return
        }
        state.stacks = result.data
        state.loadState = 'ready'
        if (state.selectedStackId === null && result.data.length > 0) state.selectedStackId = result.data[0].id
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== generation) return
        state.loadError = rejectedIpcError(reason)
        state.loadState = 'error'
      }
    },
    async previewRestack(repoPath: string, stack: Stack): Promise<boolean> {
      const state = this.repoState(repoPath)
      const generation = (this.previewGenerations[repoPath] ?? 0) + 1
      this.previewGenerations[repoPath] = generation
      state.previewState = 'loading'
      state.previewError = null
      try {
        const result = await commands.previewStackRestack(repoPath, stack)
        if (this.previewGenerations[repoPath] !== generation) return false
        if (result.status === 'error') {
          state.previewError = result.error
          state.previewState = 'error'
          return false
        }
        if (!isStackPreview(result.data)) {
          state.previewError = malformedPayloadError()
          state.previewState = 'error'
          return false
        }
        state.preview = result.data
        state.previewState = 'ready'
        return true
      } catch (reason: unknown) {
        if (this.previewGenerations[repoPath] !== generation) return false
        state.previewError = rejectedIpcError(reason)
        state.previewState = 'error'
        return false
      }
    },
    // NGG-379: the single mutating call on the clean restack path — invoked
    // by exactly one primary action. No dialog chain precedes this call.
    async applyRestack(repoPath: string, stack: Stack, preview: StackPreview): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.applyBusy) return false
      state.applyBusy = true
      state.applyError = null
      try {
        const job = newJobId(STACK_JOB_RESTACK_PREFIX)
        const result = await commands.applyStackRestack(repoPath, stack, preview, job)
        if (result.status === 'error') {
          state.applyError = result.error
          if (isRestackPreviewStaleRefusal(result.error)) {
            state.preview = null
            state.previewState = 'idle'
          }
          return false
        }
        if (!isStackOperation(result.data)) {
          state.applyError = malformedPayloadError()
          return false
        }
        state.operation = result.data
        state.preview = null
        state.previewState = 'idle'
        state.restore = null
        state.restoreError = null
        await this.load(repoPath)
        await this.afterMutation(repoPath)
        return true
      } catch (reason: unknown) {
        state.applyError = rejectedIpcError(reason)
        return false
      } finally {
        state.applyBusy = false
      }
    },
    async continueNode(repoPath: string, operationId: string, branchName: string): Promise<boolean> {
      return this.runOperationStep(repoPath, () => commands.continueStackRestack(repoPath, operationId, branchName, newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async skipNode(repoPath: string, operationId: string, branchName: string): Promise<boolean> {
      return this.runOperationStep(repoPath, () => commands.skipStackRestackNode(repoPath, operationId, branchName, newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async abortOperation(repoPath: string, operationId: string): Promise<boolean> {
      return this.runOperationStep(repoPath, () => commands.abortStackRestack(repoPath, operationId, newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async restoreBackup(repoPath: string, operationId: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.restoreBusy) return false
      state.restoreBusy = true
      state.restoreError = null
      try {
        const result = await commands.restoreStackBackup(repoPath, operationId, newJobId(STACK_JOB_RESTORE_PREFIX))
        if (result.status === 'error') {
          state.restoreError = result.error
          return false
        }
        if (!isStackBackupRestore(result.data)) {
          state.restoreError = malformedPayloadError()
          return false
        }
        if (result.data.operationId !== operationId || (state.operation !== null && result.data.stackId !== state.operation.stackId)) {
          state.restoreError = malformedPayloadError()
          return false
        }
        state.restore = result.data
        await this.load(repoPath)
        await this.loadRecoveries(repoPath)
        await this.afterMutation(repoPath)
        return true
      } catch (reason: unknown) {
        state.restoreError = rejectedIpcError(reason)
        return false
      } finally {
        state.restoreBusy = false
      }
    },
    async runOperationStep(repoPath: string, call: () => ReturnType<typeof commands.continueStackRestack>): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.operationBusy) return false
      state.operationBusy = true
      state.operationError = null
      try {
        const result = await call()
        if (result.status === 'error') {
          state.operationError = result.error
          return false
        }
        if (!isStackOperation(result.data)) {
          state.operationError = malformedPayloadError()
          return false
        }
        state.operation = result.data
        await this.load(repoPath)
        await this.loadRecoveries(repoPath)
        await this.afterMutation(repoPath)
        return true
      } catch (reason: unknown) {
        state.operationError = rejectedIpcError(reason)
        return false
      } finally {
        state.operationBusy = false
      }
    },
    selectPause(repoPath: string, branchName: string | null): void {
      this.repoState(repoPath).selectedPauseBranch = branchName
    },
    async loadRecoveries(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      state.recoveryLoadState = 'loading'
      state.recoveryError = null
      try {
        const [incomplete, recoverable] = await Promise.all([
          commands.listIncompleteStackOperations(repoPath),
          commands.listRecoverableStackOperations(repoPath),
        ])
        if (incomplete.status === 'error') {
          state.recoveryError = incomplete.error
          state.recoveryLoadState = 'error'
          return
        }
        if (recoverable.status === 'error') {
          state.recoveryError = recoverable.error
          state.recoveryLoadState = 'error'
          return
        }
        if (!isStackOperationList(incomplete.data) || !isStackOperationList(recoverable.data)) {
          state.recoveryError = malformedPayloadError()
          state.recoveryLoadState = 'error'
          return
        }
        state.incompleteOperations = incomplete.data
        state.recoverableOperations = recoverable.data
        state.recoveryLoadState = 'ready'
      } catch (reason: unknown) {
        state.recoveryError = rejectedIpcError(reason)
        state.recoveryLoadState = 'error'
      }
    },
    // NGG-379: read-only probe; it only opens the restack preview affordance
    // and never applies anything on its own.
    async checkUpstreamMerge(
      repoPath: string,
      stackId: string,
      probe: StackUpstreamMergeProbe,
      providerHint: StackMergeProviderHint = DEFAULT_MERGE_PROVIDER_HINT,
    ): Promise<boolean> {
      const state = this.repoState(repoPath)
      try {
        const result = await commands.detectStackMerge(repoPath, probe.parentTipOid, probe.forkOid, probe.upstreamTipOid, providerHint)
        if (result.status === 'error') {
          state.upstreamMergeError = result.error
          return false
        }
        if (!isStackMergeDetection(result.data)) {
          state.upstreamMergeError = malformedPayloadError()
          return false
        }
        if (result.data.kind === 'notMerged') return true
        if (state.upstreamMergeBanner === null) {
          state.upstreamMergeBanner = {
            stackId,
            edge: probe.edge,
            newBaseBranch: probe.upstreamBranch,
            detection: result.data,
          }
        }
        return true
      } catch (reason: unknown) {
        state.upstreamMergeError = rejectedIpcError(reason)
        return false
      }
    },
    // NGG-379: bounded, cached fan-out — only a resolved verdict is cached, and
    // truncation is reported through upstreamMergeScanIncomplete. An existing
    // banner never blocks the sweep (NGG-379 Minor 1): a new merge verdict
    // never overwrites it, so retrying a failed probe still runs.
    async checkUpstreamMerges(repoPath: string, branchTips: ReadonlyMap<string, string>): Promise<void> {
      const state = this.repoState(repoPath)
      const bannerAtStart = state.upstreamMergeBanner
      state.upstreamMergeError = null
      state.upstreamMergeScanIncomplete = false
      let scanned = 0
      for (const stack of state.stacks) {
        if (stackUpstreamMergeUnresolvedEdgeCount(stack, branchTips) > 0) state.upstreamMergeScanIncomplete = true
        for (const probe of stackUpstreamMergeProbes(stack, branchTips)) {
          const digest = stackUpstreamMergeProbeDigest(probe)
          if (state.upstreamMergeChecked.has(digest)) continue
          if (scanned >= STACK_UPSTREAM_MERGE_SCAN_LIMIT) {
            state.upstreamMergeScanIncomplete = true
            return
          }
          scanned += 1
          if (await this.checkUpstreamMerge(repoPath, stack.id, probe)) state.upstreamMergeChecked.add(digest)
          if (state.upstreamMergeBanner !== bannerAtStart) return
        }
      }
    },
    dismissUpstreamMergeBanner(repoPath: string): void {
      this.repoState(repoPath).upstreamMergeBanner = null
    },
    async openUpstreamMergePreview(repoPath: string, stackId: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      const stack = state.stacks.find((candidate) => candidate.id === stackId) ?? null
      if (stack === null) return false
      this.selectStack(repoPath, stackId)
      return this.previewRestack(repoPath, stack)
    },
    async detectImportable(repoPath: string, source: StackForeignStackSource = unwiredForeignStackSource): Promise<void> {
      const state = this.repoState(repoPath)
      const detection = await source.detect(repoPath)
      const digest = foreignDetectionDigest(detection)
      if (state.importDismissed && digest !== null && digest !== state.dismissedImportDigest) {
        state.importDismissed = false
        state.importReoffered = true
      }
      if (state.importDismissed) return
      state.importDetection = detection
    },
    dismissImportOffer(repoPath: string): void {
      const state = this.repoState(repoPath)
      state.importDismissed = true
      state.importReoffered = false
      state.dismissedImportDigest = foreignDetectionDigest(state.importDetection)
    },
    // NGG-379: import confirm is the single mutating gesture — one createStack
    // per previewed stack, rolled back via deleteStack on the first refusal.
    async confirmImport(repoPath: string, preview: StackImportPreview, tool: ForeignStackTool): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.importBusy) return false
      if (!isStackImportPreview(preview)) {
        state.importError = malformedPayloadError()
        return false
      }
      state.importBusy = true
      state.importError = null
      state.importRollback = 'none'
      const created: StackId[] = []
      try {
        for (const stack of preview.stacks) {
          const result = await commands.createStack(repoPath, stack)
          if (result.status === 'error') {
            state.importError = result.error
            state.importRollback = await this.rollbackImport(repoPath, created)
            await this.load(repoPath)
            return false
          }
          created.push(stack.id)
        }
        state.showHandoffNotice = true
        state.handoffTool = tool
        state.importDetection = { kind: 'none' }
        state.importReoffered = false
        await this.load(repoPath)
        await this.afterMutation(repoPath)
        return true
      } catch (reason: unknown) {
        state.importError = rejectedIpcError(reason)
        state.importRollback = await this.rollbackImport(repoPath, created)
        return false
      } finally {
        state.importBusy = false
      }
    },
    async rollbackImport(repoPath: string, created: readonly StackId[]): Promise<StackImportRollback> {
      if (created.length === 0) return 'none'
      for (const stackId of [...created].reverse()) {
        try {
          const result = await commands.deleteStack(repoPath, stackId)
          if (result.status === 'error') return 'rollbackFailed'
        } catch {
          return 'rollbackFailed'
        }
      }
      return 'rolledBack'
    },
    dismissHandoffNotice(repoPath: string): void {
      this.repoState(repoPath).showHandoffNotice = false
    },
  },
})
