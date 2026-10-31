import { defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { UnlistenFn } from '@tauri-apps/api/event'

import { ipcErrorCode, isJobSuperseded, isNonFailureOperation, isTransientBusy, toIpcError } from '@/utils/ipcError'
import { isRetryableTransient, isWorktreeLeaseBusy } from '@/utils/transientErrors'
import { isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import {
  FOREIGN_STACK_TOOLS,
  foreignDetectionDigest,
  isStack,
  isStackBackupRestore,
  isStackRestorePointList,
  isStackCheckoutRefresh,
  isStackImportPreview,
  isStackListingPayload,
  isStackReconciliation,
  isStackMergeDetection,
  isStackNavigationView,
  isStackOperation,
  isStackOperationList,
  isStackPreview,
  stackJoinBranchNames,
  stackUpstreamMergeProbeDigest,
  stackUpstreamMergeProbes,
  stackUpstreamMergeUnresolvedEdgeCount,
} from '@/composables/useStackPlan'
import type {
  ForeignStackDetection,
  ForeignStackProbeResult,
  StackListingPayload,
  StackForeignStackSource,
  StackUpstreamMergeProbe,
} from '@/composables/useStackPlan'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_OPERATION_HISTORY_LIMIT,
  STACK_INITIAL_NODE_COUNT,
  STACK_OID_PATTERN,
  STACK_COPY,
  STACK_JOB_RESTACK_PREFIX,
  STACK_JOB_RESTORE_PREFIX,
  STACK_JOB_SUBMISSION_PREFIX,
  STACK_REFUSAL_COPY,
  STACK_IMPORT_VERIFICATION_REASON_LABELS,
  STACK_UNIMPORTABLE_REASON_LABELS,
  STACK_REFRESH_FAILURE_COPY,
  STACK_STALE_CHECKOUT_REFUSAL,
  STACK_UPSTREAM_MERGE_SCAN_LIMIT,
} from '@/constants/stacks'
import { STACK_VIEW_COPY, STACK_ROW_COPY, STACK_ROW_PR_STATES, STACK_ROW_REVIEW_STATES, STACK_BRANCH_UNAVAILABLE_REASONS, STACK_BRANCH_UNAVAILABLE_COPY, STACK_CREATE_FAILURE_IDENTITY, STACK_VIEW_MESSAGE_IDENTITY } from '@/constants/stackView'
import { STACK_OVERRIDE_REJECTION_LABELS, STACK_UNPROJECTED_LABELS } from '@/constants/stackModes'
import { useRepositoryStore } from '@/stores/repository'
import { useProvidersStore } from '@/stores/providers'
import { openChangeRequestInBrowser } from '@/api/remoteBranchReview'
import { REPOSITORY_GONE_ERROR_CODES, REPOSITORY_REFRESH, isRepositoryChangeCode } from '@/constants/repositoryRefresh'
import { useMessagesStore, type MessageInput } from '@/stores/messages'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import type {
  ForeignStackTool,
  IpcError,
  JobId,
  Result,
  Stack,
  StackBackupRestore,
  StackSubmissionAction,
  StackSubmissionPreview,
  StackSubmissionReceipt,
  StackSubmissionRemoteTip,
  StackEdge,
  StackImportPreview,
  StackMembershipChoice,
  StackMergeDetection,
  StackMergeProviderHint,
  StackNavigationView,
  StackOperation,
  StackPause,
  StackPreview,
  StackProviderProjection,
  StackRestorePoint,
  StackReconciliation,
  StackBranchSummary,
  WorktreeOverlapReport,
} from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'

export type StackLoadState = 'idle' | 'loading' | 'ready' | 'error'

type StackRetryMode = 'read' | 'lease' | 'none'

function retryableStackError(reason: unknown, mode: StackRetryMode): boolean {
  if (mode === 'none') return false
  if (mode === 'lease') return isWorktreeLeaseBusy(reason)
  return isRepositoryChangeCode(ipcErrorCode(reason)) || isTransientBusy(reason)
}

async function retryStackRequest<T>(read: () => Promise<Result<T, IpcError>>,
  current: () => boolean, mode: StackRetryMode = 'read'): Promise<Result<T, IpcError> | null> {
  let identityAttempts = 0
  for (;;) {
    if (!current()) return null
    try {
      const result = await read()
      if (!current()) return null
      if (result.status !== 'error' || !retryableStackError(result.error, mode)) return result
      if (isRepositoryChangeCode(result.error.code)
        && ++identityAttempts >= REPOSITORY_REFRESH.identityRetryAttempts) return result
    } catch (reason: unknown) {
      if (!current()) return null
      if (!retryableStackError(reason, mode)) throw reason
      if (isRepositoryChangeCode(ipcErrorCode(reason))
        && ++identityAttempts >= REPOSITORY_REFRESH.identityRetryAttempts) throw reason
    }
    await new Promise<void>(resolve => setTimeout(resolve, REPOSITORY_REFRESH.watchRetryInitialMs))
  }
}

const DEFAULT_MERGE_PROVIDER_HINT: StackMergeProviderHint = 'unknown'
const STACK_MESSAGE_KIND = {
  submission: 'stack-submission',
  restore: 'stack-restore',
  branchSummary: 'stack-branch-summary',
  discovery: 'stack-discovery',
  reconciliation: 'stack-reconciliation',
  submissionPreview: 'stack-submission-preview',
  importing: 'stack-import',
} as const

// see NGG-458: parentTipOid is the tip the probe recorded, not a fresh ref
// read — it is the only value that survives the parent branch being deleted.
export interface UpstreamMergeBanner {
  stackId: string
  edge: StackEdge
  newBaseBranch: string
  parentTipOid: string
  detection: StackMergeDetection
}

interface StackRepoState {
  overlapReport: WorktreeOverlapReport | null
  loadState: StackLoadState
  stacks: Stack[]
  discoveryCandidates: StackListingPayload['candidates']
  adoptionBusy: boolean
  adoptionError: IpcError | null
  discoveryState: StackListingPayload['discoveryState']
  loadError: IpcError | null
  repositoryUnavailableError: IpcError | null
  repositoryLoadGeneration: number
  reconciliationByStack: Record<string, StackReconciliation[]>
  reconciliationErrors: Record<string, IpcError>
  reconciliationPending: Record<string, boolean>
  branchSummaryState: StackLoadState
  branchSummaries: StackBranchSummary[]
  branchSummaryError: IpcError | null
  branchActionBusy: string | null
  renameBusy: boolean
  createBusy: boolean
  createError: IpcError | null
  lastRefreshedAt: number | null
  selectedStackId: string | null

  previewState: StackLoadState
  preview: StackPreview | null

  submissionPreviewState: StackLoadState
  submissionPreview: StackSubmissionPreview | null
  submissionBusy: boolean
  submissionReceipt: StackSubmissionReceipt | null

  applyBusy: boolean

  operation: StackOperation | null
  operationsByStack: Record<string, StackOperation[]>
  restoresByStack: Record<string, StackBackupRestore>
  operationBusy: boolean
  selectedPauseBranch: string | null

  restoreBusy: boolean
  restoreError: IpcError | null
  restoreAttemptOperationId: string | null
  restore: StackBackupRestore | null
  restorePointLoadState: StackLoadState
  restorePointError: IpcError | null
  restorePointOperationErrors: Record<string, IpcError>
  restorePoints: StackRestorePoint[]

  checkoutRefreshBusy: boolean

  incompleteOperations: StackOperation[]
  recoverableOperations: StackOperation[]

  joinNavigation: Record<string, StackNavigationView>

  upstreamMergeBanner: UpstreamMergeBanner | null
  upstreamMergeError: IpcError | null
  upstreamMergeChecked: Set<string>
  upstreamMergeScanIncomplete: boolean
  upstreamMergeReparentBusy: boolean
  upstreamMergeReparentedEdge: StackEdge | null

  importDetection: ForeignStackDetection
  importDetectionError: IpcError | null
  importDetectionBusy: boolean
  dismissedImports: Partial<Record<ForeignStackTool, string | null>>
  pendingImports: ForeignStackDetection[]
  importReoffered: boolean
  importBusy: boolean
  showHandoffNotice: boolean
  handoffTool: ForeignStackTool | null
}

function initialRepoState(): StackRepoState {
  return {
    overlapReport: null,
    loadState: 'idle', stacks: [], discoveryCandidates: [], discoveryState: 'available',
    adoptionBusy: false, adoptionError: null, loadError: null, selectedStackId: null,
    repositoryUnavailableError: null, repositoryLoadGeneration: 0,
    reconciliationByStack: {}, reconciliationErrors: {}, reconciliationPending: {},
    branchSummaryState: 'idle', branchSummaries: [], branchSummaryError: null,
    branchActionBusy: null, renameBusy: false,
    createBusy: false, createError: null, lastRefreshedAt: null,
    previewState: 'idle', preview: null,
    submissionPreviewState: 'idle', submissionPreview: null,
    submissionBusy: false,
    submissionReceipt: null,
    applyBusy: false,
    operationsByStack: {}, restoresByStack: {},
    operation: null, operationBusy: false, selectedPauseBranch: null,
    restoreBusy: false, restoreError: null, restoreAttemptOperationId: null, restore: null,
    restorePointLoadState: 'idle', restorePointError: null, restorePointOperationErrors: {}, restorePoints: [],
    checkoutRefreshBusy: false,
    incompleteOperations: [], recoverableOperations: [],
    joinNavigation: {},
    upstreamMergeBanner: null, upstreamMergeError: null, upstreamMergeChecked: new Set<string>(),
    upstreamMergeScanIncomplete: false,
    upstreamMergeReparentBusy: false, upstreamMergeReparentedEdge: null,
    importDetection: { kind: 'none' }, dismissedImports: {}, pendingImports: [],
    importReoffered: false, importBusy: false, importDetectionError: null,
    importDetectionBusy: false,
    showHandoffNotice: false, handoffTool: null,
  }
}

function malformedPayloadError(): IpcError {
  return { code: 'validation', message: STACK_COPY.ipcFailed }
}

function stackIpcError(reason: unknown): IpcError {
  if (isRecord(reason) && typeof reason.code === 'string' && isIpcErrorCode(reason.code) &&
    typeof reason.message === 'string') return { code: reason.code, message: reason.message }
  return toIpcError(reason, STACK_COPY.ipcFailed)
}

function recordRepositoryUnavailable(state: StackRepoState, error: IpcError): void {
  if (!REPOSITORY_GONE_ERROR_CODES.has(error.code)) return
  state.repositoryUnavailableError = error
  state.stacks = []
}

function isSubmissionRemoteTip(value: unknown): value is StackSubmissionRemoteTip {
  return isRecord(value) && (value.kind === 'absent' ||
    (value.kind === 'atOid' && typeof value.oid === 'string' && value.oid.length > 0))
}

function isSubmissionBinding(value: unknown): boolean {
  return isRecord(value) && typeof value.provider === 'string' &&
    (value.provider === 'gitHub' || value.provider === 'gitLab') &&
    typeof value.accountId === 'string' && typeof value.remoteRepositoryId === 'string' &&
    (value.sourceRepositoryId === null || typeof value.sourceRepositoryId === 'string') &&
    typeof value.changeRequestNumber === 'number' && Number.isSafeInteger(value.changeRequestNumber) &&
    typeof value.lastSeenHeadOid === 'string' && typeof value.targetBranch === 'string' &&
    (value.state === 'open' || value.state === 'closed' || value.state === 'merged' || value.state === 'locked')
}

function isProjectedBase(value: unknown): boolean {
  return isRecord(value) && typeof value.branchName === 'string' && typeof value.targetBranch === 'string'
}

function isProjectedChain(value: unknown): boolean {
  return isRecord(value) && Array.isArray(value.bottomToTopBranches) &&
    value.bottomToTopBranches.every((branchName) => typeof branchName === 'string')
}

function isSubmissionLayer(value: unknown): boolean {
  return isRecord(value) && typeof value.branchName === 'string' && value.branchName.length > 0 &&
    typeof value.tipOid === 'string' && value.tipOid.length > 0 &&
    (value.providerBinding === null || isSubmissionBinding(value.providerBinding))
}

function isSubmissionAction(value: unknown): value is StackSubmissionAction {
  if (!isRecord(value)) return false
  if (value.kind === 'leasePush') {
    return isSubmissionLayer(value.layer) && isSubmissionRemoteTip(value.leaseFence)
  }
  if (value.kind === 'retargetBase' || value.kind === 'unstackPullRequest' || value.kind === 'addToNativeStack') {
    return typeof value.branchName === 'string' && isSubmissionBinding(value.binding) &&
      (value.kind === 'retargetBase' ? isProjectedBase(value.projectedBase) : isProjectedChain(value.projectedChain))
  }
  return value.kind === 'createNativeStack' && isProjectedChain(value.projectedChain) &&
    Array.isArray(value.bindings) && value.bindings.every(isSubmissionBinding)
}

function isSubmissionPreview(value: unknown, stack: Stack): value is StackSubmissionPreview {
  if (!isRecord(value) || typeof value.repositoryIdentity !== 'string' || value.repositoryIdentity.length === 0) return false
  if (typeof value.stackId !== 'string' || value.stackId.length === 0 ||
    (value.rootBranch !== null && typeof value.rootBranch !== 'string') ||
    typeof value.remoteName !== 'string' || value.remoteName.length === 0 ||
    typeof value.stackSchemaVersion !== 'number' || !Number.isSafeInteger(value.stackSchemaVersion) ||
    typeof value.trunkBranch !== 'string' ||
    !Array.isArray(value.layersBottomToTop) || value.layersBottomToTop.length === 0 ||
    !value.layersBottomToTop.every(isSubmissionLayer) || !Array.isArray(value.observedRemoteTips) ||
    value.observedRemoteTips.length !== stack.nodes.length ||
    !value.observedRemoteTips.every((tip) => isRecord(tip) && typeof tip.branchName === 'string' && isSubmissionRemoteTip(tip.tip)) ||
    !Array.isArray(value.plannedActions) || !value.plannedActions.every(isSubmissionAction) ||
    !isRecord(value.providerProjection)) return false
  const layerNames = value.layersBottomToTop.map((layer) => (layer as Record<string, unknown>).branchName)
  const observedNames = value.observedRemoteTips.map((tip) => (tip as Record<string, unknown>).branchName)
  return new Set(layerNames).size === layerNames.length &&
    new Set(observedNames).size === observedNames.length &&
    layerNames.every((branchName) => observedNames.includes(branchName)) &&
    stack.nodes.every((node) => observedNames.includes(node.branchName))
}

function isSubmissionReceipt(value: unknown): value is StackSubmissionReceipt {
  if (!isRecord(value) || typeof value.operationId !== 'string' || value.operationId.length === 0 || !isRecord(value.outcome)) return false
  const outcome = value.outcome
  if (outcome.kind === 'completed') return true
  if (outcome.kind === 'rejected') {
    const rejection = outcome.firstRejection
    const validRejection = isRecord(rejection) && (
      (rejection.kind === 'provider' && isSubmissionAction(rejection.action)) ||
      (rejection.kind === 'leasePush' && isSubmissionLayer(rejection.layer) &&
        isSubmissionRemoteTip(rejection.leaseFence) && isSubmissionRemoteTip(rejection.observedRemoteTip))
    )
    return validRejection && Array.isArray(outcome.inconsistentProviderBindings) &&
      outcome.inconsistentProviderBindings.every(isSubmissionBinding) && Array.isArray(outcome.unattemptedActions) &&
      outcome.unattemptedActions.every(isSubmissionAction)
  }
  return outcome.kind === 'uncertain' && isRecord(outcome.delivery) &&
    Array.isArray(outcome.delivery.confirmedActions) && outcome.delivery.confirmedActions.every(isSubmissionAction) &&
    isSubmissionAction(outcome.delivery.uncertainAction) && Array.isArray(outcome.delivery.unattemptedActions) &&
    outcome.delivery.unattemptedActions.every(isSubmissionAction)
}

function publishSubmissionFailure(repoPath: string, stackId: string, message: string, detail?: string,
  code?: string): void {
  if (isNonFailureOperation({ code }) || isRetryableTransient({ code })) return
  const subject = JSON.stringify([repoPath, stackId])
  const identity = { kind: STACK_MESSAGE_KIND.submission, subject }
  useMessagesStore().add({ key: `stack-submission:${subject}`,
    identity, failure: { kind: identity.kind, code, repository: repoPath }, severity: 'error',
    source: STACK_COPY.submissionConfirm, text: message, detail })
}

function submissionPreviewFailureKey(repoPath: string, stackId: string, rootBranch: string | null): string {
  return `stack-submission:${JSON.stringify([repoPath, stackId, 'preview', rootBranch])}`
}

function publishSubmissionPreviewFailure(repoPath: string, stackId: string, rootBranch: string | null, error: IpcError): void {
  const subject = JSON.stringify([repoPath, stackId, 'preview', rootBranch])
  const identity = { kind: STACK_MESSAGE_KIND.submission, subject }
  useMessagesStore().add({ key: `stack-submission:${subject}`,
    identity, failure: { kind: identity.kind, code: error.code, repository: repoPath }, severity: 'error',
    source: STACK_COPY.submissionPreviewHeading, text: stackRefusalMessage(error) })
}

export function stackRefusalMessage(error: IpcError): string {
  if (error.refusal?.kind === 'stackCheckoutRefreshFailed') {
    const { completedPaths, failedPath, untouchedPaths } = error.refusal
    return [
      ...completedPaths.map((path) => `${STACK_REFRESH_FAILURE_COPY.completed} ${path}`),
      `${STACK_REFRESH_FAILURE_COPY.failed} ${failedPath}`,
      ...untouchedPaths.map((path) => `${STACK_REFRESH_FAILURE_COPY.untouched} ${path}`),
    ].join('\n')
  }
  if (error.refusal?.kind !== 'stack') return error.message
  return STACK_REFUSAL_COPY[error.refusal.reason]
}

function publishUpstreamMergeReparentFailure(repoPath: string, stackId: string, error: IpcError): void {
  const subject = JSON.stringify([repoPath, stackId, 'upstream-merge-reparent'])
  const identity = { kind: STACK_MESSAGE_KIND.reconciliation, subject }
  useMessagesStore().add({ key: `stack-reparent:${subject}`,
    identity, failure: { kind: identity.kind, code: error.code, repository: repoPath }, severity: 'error',
    source: STACK_COPY.upstreamMergeReparentFailed, text: STACK_COPY.upstreamMergeReparentFailed,
    detail: stackRefusalMessage(error) })
}

function publishStackFailure(repoPath: string, subject: string, source: string, error: IpcError,
  action?: MessageInput['action'], identity?: MessageInput['identity']): void {
  if (isNonFailureOperation(error) || isRetryableTransient(error)) return
  useMessagesStore().add({ key: `stack:${repoPath}:${subject}`,
    identity: identity ?? { kind: 'message', subject: JSON.stringify([repoPath, subject]) },
    failure: { kind: 'stack', code: error.code, repository: repoPath },
    severity: 'error', source, text: stackRefusalMessage(error), action })
}

function recordStackUiFailure(repoPath: string | null, subject: string, identityKey: string, message: string): void {
  useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath, subject, identityKey }, message, null)
}

function resolveStackFailure(repoPath: string, subject: string): void {
  useMessagesStore().dismissIdentity({ kind: 'message', subject: JSON.stringify([repoPath, subject]) },
    { kind: 'stack', repository: repoPath })
}

function stackLoadRetry(repoPath: string): MessageInput['action'] {
  return { label: BACKGROUND_TASK_COPY.retry, identity: `stack:${repoPath}:load`, run: async () => {
    const repository = useRepositoryStore()
    if (repository.loadState === 'error') await repository.loadRepository(repoPath)
    await useStacksStore().reload(repoPath)
  } }
}

function publishRestoreOutcome(repoPath: string, operationId: string, text: string, failed: boolean): void {
  if (!failed) useMessagesStore().dismissKey(`stack-restore:${repoPath}:${operationId}`)
  useMessagesStore().add({ key: `stack-restore:${repoPath}:${operationId}`,
    identity: { kind: STACK_MESSAGE_KIND.restore, subject: JSON.stringify([repoPath, operationId]) },
    failure: failed ? { kind: STACK_MESSAGE_KIND.restore, repository: repoPath } : undefined,
    severity: failed ? 'error' : 'info', source: STACK_COPY.undo, text })
}

function publishRestoreFailure(repoPath: string, operationId: string, error: IpcError): void {
  publishRestoreOutcome(repoPath, operationId, stackRefusalMessage(error), true)
}

function submissionRecoveryErrorMessage(error: IpcError): string {
  if (error.refusal?.kind === 'stack') return stackRefusalMessage(error)
  return STACK_VIEW_COPY.recoverSubmissionFailed
}

function publishSubmissionRecoveryFailure(repoPath: string, operationId: string, error: IpcError): void {
  if (isWorktreeLeaseBusy(error)) return
  useMessagesStore().add({ key: `stack-submission-recovery:${repoPath}:${operationId}`,
    failure: { kind: STACK_MESSAGE_KIND.submission, code: error.code, repository: repoPath },
    severity: 'error', source: STACK_VIEW_COPY.recoverSubmissionFailed,
    text: submissionRecoveryErrorMessage(error) })
}

function isRestackPreviewStaleRefusal(error: IpcError): boolean {
  return error.refusal?.kind === 'stack' && error.refusal.reason === 'restackPreviewStale'
}

// see NGG-426: the one refusal the stack panel answers with an affordance
// rather than only a message.
export function isStaleCheckoutRefusal(error: IpcError | null): boolean {
  return error !== null && error.refusal?.kind === 'stack' && error.refusal.reason === STACK_STALE_CHECKOUT_REFUSAL
}

function sameStackEdge(candidate: StackEdge, target: StackEdge): boolean {
  return candidate.childBranch === target.childBranch &&
    candidate.parentBranch === target.parentBranch &&
    candidate.primary === target.primary
}

export function upstreamMergeReparentOffered(banner: UpstreamMergeBanner | null): boolean {
  return banner !== null && banner.detection.kind === 'merged'
}

const STACK_JOB_SESSION = crypto.randomUUID()
function newJobId(prefix: string): Promise<JobId> {
  return issueJobId(`${prefix}${STACK_JOB_SESSION}`)
}

function submissionPreviewIdentity(repoPath: string, stackId: string, rootBranch: string | null): string {
  return JSON.stringify([repoPath, stackId, rootBranch])
}

interface StackStoreState {
  overlapGenerations: Record<string, number>
  repos: Record<string, StackRepoState>
  revisions: Record<string, number>
  reloading: Record<string, boolean>
  generations: Record<string, number>
  reconciliationGenerations: Record<string, number>
  branchSummaryGenerations: Record<string, number>
  previewGenerations: Record<string, number>
  joinGenerations: Record<string, number>
  submissionPreviewGenerations: Record<string, number>
  submissionPreviewTaskIds: Record<string, BackgroundTaskId>
  activeSubmissionPreviewKeys: Record<string, string | null>
  importDetectionGenerations: Record<string, number>
  restorePointGenerations: Record<string, number>
}

export const ipcForeignStackSource: StackForeignStackSource = {
  async detect(repoPath: string, current: () => boolean = () => true): Promise<ForeignStackProbeResult[]> {
    const detections: ForeignStackProbeResult[] = []
    for (const tool of FOREIGN_STACK_TOOLS) {
      try {
        const result = await retryStackRequest(() => commands.previewStackImport(repoPath, tool), current)
        if (result === null) return detections
        if (result.status === 'error') {
          const refusal = result.error.refusal?.kind === 'stack' ? result.error.refusal.reason : null
          if (refusal === 'foreignSchemaUnsupported') detections.push({ kind: 'unsupportedVersion', tool, detail: result.error.message })
          else if (refusal === 'foreignToolBusy') detections.push({ kind: 'busy', tool, detail: result.error.message })
          else throw result.error
          continue
        }
        if (result.data === null) continue
        if (!isStackImportPreview(result.data)) throw malformedPayloadError()
        detections.push(result.data.stacks.length === 0
          ? { kind: 'nothingImportable', tool, snapshot: result.data.snapshot }
          : { kind: 'importable', tool, preview: result.data })
      } catch (reason: unknown) {
        detections.push({ kind: 'failed', tool, error: toIpcError(reason, STACK_COPY.ipcFailed) })
      }
    }
    return detections
  },
}

const reloadFlights = new WeakMap<object, Map<string, Promise<void>>>()
const overlapListeners = new WeakMap<object, { active: boolean; unlisten?: UnlistenFn }>()
const overlapDisposeWrapped = new WeakSet<object>()
const OVERLAP_GENERATION_CHANGED_EVENT = 'worktree-overlap-generation-changed'

function isOverlapGenerationChanged(value: unknown): value is { repoPath: string; generation: string } {
  return isRecord(value) && typeof value.repoPath === 'string' && value.repoPath.length > 0 &&
    typeof value.generation === 'string' && value.generation.length > 0
}

function isWorktreeOverlapReport(value: unknown): value is WorktreeOverlapReport {
  return isRecord(value) && typeof value.generation === 'string' && value.generation.length > 0 &&
    Array.isArray(value.overlaps) && Array.isArray(value.unavailable) && Array.isArray(value.truncated)
}

function isStackBranchSummary(value: unknown): value is StackBranchSummary {
  return isRecord(value) && typeof value.branchName === 'string' &&
    typeof value.parentBranch === 'string' &&
    (value.parentTipOid === null || (typeof value.parentTipOid === 'string' && STACK_OID_PATTERN.test(value.parentTipOid))) &&
    (value.baseOid === null || (typeof value.baseOid === 'string' && STACK_OID_PATTERN.test(value.baseOid))) &&
    (value.tipOid === null || (typeof value.tipOid === 'string' && STACK_OID_PATTERN.test(value.tipOid))) &&
    typeof value.ahead === 'number' && Number.isSafeInteger(value.ahead) && value.ahead >= 0 &&
    typeof value.behind === 'number' && Number.isSafeInteger(value.behind) && value.behind >= 0 &&
    typeof value.filesChanged === 'number' && Number.isSafeInteger(value.filesChanged) && value.filesChanged >= 0 &&
    typeof value.additions === 'number' && Number.isSafeInteger(value.additions) && value.additions >= 0 &&
    typeof value.deletions === 'number' && Number.isSafeInteger(value.deletions) && value.deletions >= 0 &&
    Array.isArray(value.commits) && value.commits.every((commit) => isRecord(commit) &&
      typeof commit.oid === 'string' && STACK_OID_PATTERN.test(commit.oid) && typeof commit.subject === 'string') &&
    typeof value.commitsTruncated === 'boolean' && typeof value.checkedOut === 'boolean' &&
    typeof value.canAdoptTip === 'boolean' &&
    (value.unavailable !== null || (value.tipOid !== null && value.parentTipOid !== null && value.baseOid !== null)) &&
    (value.unavailable === null || value.canAdoptTip === false) &&
    (value.pullRequest === null || (isRecord(value.pullRequest) && typeof value.pullRequest.state === 'string' && STACK_ROW_PR_STATES.has(value.pullRequest.state) &&
      (value.pullRequest.ciStatus === null || typeof value.pullRequest.ciStatus === 'string') &&
      (value.pullRequest.reviewDecision === null || (typeof value.pullRequest.reviewDecision === 'string' && STACK_ROW_REVIEW_STATES.has(value.pullRequest.reviewDecision))) &&
      typeof value.pullRequest.stale === 'boolean')) &&
    (value.unavailable === null || (typeof value.unavailable === 'string' && STACK_BRANCH_UNAVAILABLE_REASONS.has(value.unavailable)))
}

function isStackBranchSummaryList(value: unknown, stack: Stack): value is StackBranchSummary[] {
  if (!Array.isArray(value) || value.length !== stack.nodes.length || !value.every(isStackBranchSummary)) return false
  const names = new Set(value.map((row) => row.branchName))
  return names.size === stack.nodes.length && stack.nodes.every((node) => names.has(node.branchName)) &&
    value.every((row) => stack.edges.some((edge) => edge.primary && edge.childBranch === row.branchName && edge.parentBranch === row.parentBranch))
}

export const useStacksStore = defineStore('stacks', {
  state: (): StackStoreState => ({
    overlapGenerations: {},
    repos: {}, revisions: {}, reloading: {}, generations: {}, reconciliationGenerations: {}, branchSummaryGenerations: {}, previewGenerations: {}, joinGenerations: {},
    submissionPreviewGenerations: {}, submissionPreviewTaskIds: {}, activeSubmissionPreviewKeys: {},
    importDetectionGenerations: {}, restorePointGenerations: {},
  }),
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
    openBranchHistory(repoPath: string | null, branchName: string): string | null {
      if (repoPath === null) {
        recordStackUiFailure(null, STACK_ROW_COPY.openHistory, branchName, STACK_ROW_COPY.historyUnavailable)
        return null
      }
      const tipOid = this.repoState(repoPath).branchSummaries.find((row) => row.branchName === branchName)?.tipOid
      if (tipOid !== null && tipOid !== undefined) return tipOid
      recordStackUiFailure(repoPath, STACK_ROW_COPY.openHistory, branchName, STACK_ROW_COPY.historyUnavailable)
      return null
    },
    openBranchDiff(repoPath: string | null, branchName: string): { baseOid: string; tipOid: string } | null {
      if (repoPath === null) {
        recordStackUiFailure(null, STACK_ROW_COPY.openDiff, branchName, STACK_ROW_COPY.diffUnavailable)
        return null
      }
      const row = this.repoState(repoPath).branchSummaries.find((candidate) => candidate.branchName === branchName)
      if (row !== undefined && row.baseOid !== null && row.tipOid !== null) {
        return { baseOid: row.baseOid, tipOid: row.tipOid }
      }
      recordStackUiFailure(repoPath, STACK_ROW_COPY.openDiff, branchName, STACK_ROW_COPY.diffUnavailable)
      return null
    },
    checkTrunkAvailability(repoPath: string | null): void {
      if (repoPath === null) return
      const state = this.repoState(repoPath)
      const candidate = this.selectedStack(repoPath)
      const repository = useRepositoryStore()
      if (candidate === null || candidate.nodes.length > 0 || state.loadState !== 'ready' ||
        repository.repoPath !== repoPath || repository.loadState !== 'ready' ||
        repository.branchesLoaded && repository.branchLoadError === null &&
          repository.localBranches.some((branch) => branch.name === candidate.trunkBranch)) return
      const messages = useMessagesStore()
      const key = STACK_VIEW_MESSAGE_IDENTITY.trunkUnavailable(repoPath, candidate.id)
      if (messages.items.some(item => item.key === key && item.text === STACK_VIEW_COPY.trunkUnavailable)) return
      messages.add({ key, severity: 'warning', failure: { kind: 'stack', repository: repoPath },
        source: STACK_VIEW_COPY.stackOverview, text: STACK_VIEW_COPY.trunkUnavailable })
    },
    async openImportReview(repoPath: string): Promise<boolean> {
      await this.detectImportable(repoPath)
      const state = this.repoState(repoPath)
      if (state.importDetection.kind === 'importable') return true
      if (state.importDetectionError !== null) return false
      useMessagesStore().add({ key: STACK_VIEW_MESSAGE_IDENTITY.importUnavailable(repoPath), severity: 'warning',
        failure: { kind: STACK_MESSAGE_KIND.importing, repository: repoPath },
        source: STACK_VIEW_COPY.importUnavailable, text: STACK_VIEW_COPY.importUnavailable })
      return false
    },
    async submitCreateStack(repoPath: string, displayName: string, trunkBranch: string, initialBranch: string): Promise<boolean> {
      const name = displayName.trim()
      if (name.length === 0) {
        recordStackUiFailure(repoPath, STACK_VIEW_COPY.createStackProgress, STACK_CREATE_FAILURE_IDENTITY.name, STACK_VIEW_COPY.createStackNameRequired)
        return false
      }
      const repository = useRepositoryStore()
      const branches = repository.repoPath === repoPath && repository.loadState === 'ready' &&
        repository.branchesLoaded && repository.branchLoadError === null
        ? repository.localBranches.map((branch) => branch.name) : []
      if (!branches.includes(trunkBranch) || !branches.includes(initialBranch) || initialBranch === trunkBranch ||
        this.repoState(repoPath).stacks.some((candidate) => candidate.nodes.some((node) => node.branchName === initialBranch))) {
        recordStackUiFailure(repoPath, STACK_VIEW_COPY.createStackProgress, STACK_CREATE_FAILURE_IDENTITY.branch, STACK_VIEW_COPY.createStackBranchRequired)
        return false
      }
      useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
        subject: STACK_VIEW_COPY.createStackProgress, identityKey: STACK_CREATE_FAILURE_IDENTITY.name })
      useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
        subject: STACK_VIEW_COPY.createStackProgress, identityKey: STACK_CREATE_FAILURE_IDENTITY.branch })
      return this.createStack(repoPath, name, trunkBranch, initialBranch)
    },
    async openPullRequest(repoPath: string, branchName: string): Promise<void> {
      const binding = this.selectedStack(repoPath)?.nodes.find((node) => node.branchName === branchName)?.providerBinding
      if (binding === null || binding === undefined) return
      const account = useProvidersStore().accounts.find((candidate) =>
        candidate.kind === binding.provider && candidate.providerAccountId === binding.accountId)
      if (account === undefined) {
        recordStackUiFailure(repoPath, STACK_ROW_COPY.openPullRequest, branchName, STACK_ROW_COPY.prOpenFailed)
        return
      }
      try {
        await openChangeRequestInBrowser(account.connectionId, binding.remoteRepositoryId, binding.changeRequestNumber)
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
          subject: STACK_ROW_COPY.openPullRequest, identityKey: branchName })
      } catch {
        recordStackUiFailure(repoPath, STACK_ROW_COPY.openPullRequest, branchName, STACK_ROW_COPY.prOpenFailed)
      }
    },
    async copyBranchName(repoPath: string, branchName: string): Promise<void> {
      try {
        await navigator.clipboard.writeText(branchName)
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
          subject: STACK_ROW_COPY.copyName, identityKey: branchName })
      } catch {
        recordStackUiFailure(repoPath, STACK_ROW_COPY.copyName, branchName, STACK_ROW_COPY.copyFailed)
      }
    },
    ensureOverlapListener(): void {
      if (!isTauri() || overlapListeners.has(this)) return
      const listener: { active: boolean; unlisten?: UnlistenFn } = { active: true }
      overlapListeners.set(this, listener)
      if (!overlapDisposeWrapped.has(this)) {
        const dispose = this.$dispose.bind(this)
        this.$dispose = () => {
          const current = overlapListeners.get(this)
          if (current !== undefined) {
            current.active = false
            current.unlisten?.()
            overlapListeners.delete(this)
          }
          dispose()
        }
        overlapDisposeWrapped.add(this)
      }
      void listen<unknown>(OVERLAP_GENERATION_CHANGED_EVENT, event => {
        if (!listener.active) return
        if (!isOverlapGenerationChanged(event.payload)) return
        if (this.repos[event.payload.repoPath] === undefined) return
        if (this.repos[event.payload.repoPath].overlapReport?.generation === event.payload.generation) return
        void this.refreshOverlaps(event.payload.repoPath)
      }).then(unlisten => {
        if (listener.active) {
          listener.unlisten = unlisten
          for (const repoPath of Object.keys(this.repos)) resolveStackFailure(repoPath, 'overlap-listener')
        }
        else unlisten()
      }).catch((reason: unknown) => {
        if (!listener.active) return
        overlapListeners.delete(this)
        for (const repoPath of Object.keys(this.repos)) {
          publishStackFailure(repoPath, 'overlap-listener', STACK_VIEW_COPY.stacks, toIpcError(reason, STACK_COPY.ipcFailed))
        }
      })
    },
    async refreshOverlaps(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const generation = (this.overlapGenerations[repoPath] ?? 0) + 1
      this.overlapGenerations[repoPath] = generation
      try {
        const result = await retryStackRequest(() => commands.getWorktreeOverlaps(repoPath),
          () => this.overlapGenerations[repoPath] === generation)
        if (this.overlapGenerations[repoPath] !== generation) return
        if (result === null) return
        if (result.status === 'error') throw result.error
        if (!isWorktreeOverlapReport(result.data)) throw malformedPayloadError()
        state.overlapReport = result.data
        resolveStackFailure(repoPath, 'overlap')
      } catch (reason: unknown) {
        if (this.overlapGenerations[repoPath] !== generation) return
        if (isJobSuperseded(reason)) return
        publishStackFailure(repoPath, 'overlap', STACK_VIEW_COPY.stacks, stackIpcError(reason))
      }
    },
    async getStackProviderProjection(repoPath: string, stack: Stack, current: () => boolean): Promise<StackProviderProjection | null> {
      const state = this.repoState(repoPath)
      const repositoryLoadGeneration = state.repositoryLoadGeneration
      const isCurrent = () => current() && state.repositoryLoadGeneration === repositoryLoadGeneration
      try {
        const result = await retryStackRequest(() => commands.getStackProviderProjection(repoPath, stack), isCurrent)
        if (!isCurrent()) return null
        if (result === null) return null
        if (result.status === 'error') throw result.error
        if (result.data.stackId !== stack.id || !isRecord(result.data.nativeChildByBranch) ||
          !Object.values(result.data.nativeChildByBranch).every(child => typeof child === 'string')) {
          throw malformedPayloadError()
        }
        useMessagesStore().dismissKey(STACK_VIEW_MESSAGE_IDENTITY.projection(repoPath))
        return result.data
      } catch (reason: unknown) {
        if (!isCurrent()) return null
        const error = stackIpcError(reason)
        if (isNonFailureOperation(error) || isTransientBusy(error)) return null
        recordRepositoryUnavailable(state, error)
        useMessagesStore().add({ key: STACK_VIEW_MESSAGE_IDENTITY.projection(repoPath),
          identity: { kind: STACK_VIEW_MESSAGE_IDENTITY.projectionKind, subject: repoPath },
          failure: { kind: STACK_VIEW_MESSAGE_IDENTITY.projectionKind, code: error.code, repository: repoPath },
          severity: 'error', source: STACK_VIEW_COPY.stacks, text: error.message })
        return null
      }
    },
    async createStack(repoPath: string, displayName: string, trunkBranch: string, initialBranch: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      const repository = useRepositoryStore()
      if (state.createBusy || state.loadState !== 'ready' || repository.repoPath !== repoPath || repository.loadState !== 'ready'
        || state.repositoryUnavailableError !== null) return false
      state.createBusy = true
      state.createError = null
      const repositoryLoadGeneration = state.repositoryLoadGeneration
      try {
        const result = await retryStackRequest(() => commands.createStack(repoPath,
          { displayName, trunkBranch, initialBranch }),
        () => state.createBusy && state.repositoryLoadGeneration === repositoryLoadGeneration, 'none')
        if (state.repositoryLoadGeneration !== repositoryLoadGeneration) return false
        if (result === null) return false
        if (result.status === 'error') {
          state.createError = result.error
          recordRepositoryUnavailable(state, result.error)
          useMessagesStore().add({ key: `stack-create:${repoPath}`, severity: 'error', source: STACK_VIEW_COPY.createStack,
            failure: { kind: STACK_VIEW_MESSAGE_IDENTITY.createKind, code: result.error.code, repository: repoPath },
            text: result.error.refusal?.kind === 'stack' && result.error.refusal.reason === 'branchInTwoStacks'
              ? STACK_VIEW_COPY.createStackDuplicate : stackRefusalMessage(result.error) })
          return false
        }
        if (!isStack(result.data) || result.data.displayName !== displayName.trim() ||
          result.data.trunkBranch !== trunkBranch || result.data.nodes.length !== STACK_INITIAL_NODE_COUNT ||
          result.data.nodes[0]?.branchName !== initialBranch) {
          state.createError = malformedPayloadError()
          publishStackFailure(repoPath, 'create', STACK_VIEW_COPY.createStack, state.createError)
          return false
        }
        try {
          await this.reload(repoPath)
        } catch (reason: unknown) {
          state.loadError = stackIpcError(reason)
          recordRepositoryUnavailable(state, state.loadError)
          state.loadState = 'error'
          publishStackFailure(repoPath, 'create-reload', STACK_COPY.loading, state.loadError)
        }
        if (state.loadState === 'ready') {
          if (state.stacks.some((candidate) => candidate.id === result.data.id)) this.selectStack(repoPath, result.data.id)
          else {
            state.loadError = malformedPayloadError()
            state.loadState = 'error'
            publishStackFailure(repoPath, 'create-reload', STACK_COPY.loading, state.loadError)
          }
        }
        useMessagesStore().dismissKey(`stack-create:${repoPath}`)
        resolveStackFailure(repoPath, 'create')
        if (state.loadState === 'ready') resolveStackFailure(repoPath, 'create-reload')
        return true
      } catch (reason: unknown) {
        if (state.repositoryLoadGeneration !== repositoryLoadGeneration) return false
        state.createError = stackIpcError(reason)
        recordRepositoryUnavailable(state, state.createError)
        publishStackFailure(repoPath, 'create', STACK_VIEW_COPY.createStack, state.createError)
        return false
      } finally {
        state.createBusy = false
      }
    },
    async renameStack(repoPath: string, stack: Stack, displayName: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.renameBusy || state.loadState !== 'ready' ||
        !state.stacks.some((candidate) => candidate.id === stack.id)) return false
      const name = displayName.trim()
      if (name.length === 0) {
        useMessagesStore().add({ key: STACK_VIEW_MESSAGE_IDENTITY.name(repoPath, stack.id), severity: 'error',
          failure: { kind: STACK_VIEW_MESSAGE_IDENTITY.renameKind, repository: repoPath },
          source: STACK_VIEW_COPY.renameStack, text: STACK_VIEW_COPY.nameRequired })
        return false
      }
      state.renameBusy = true
      const repositoryLoadGeneration = state.repositoryLoadGeneration
      try {
        const result = await retryStackRequest(() => commands.updateStack(repoPath, stack, name),
          () => state.renameBusy && state.repositoryLoadGeneration === repositoryLoadGeneration, 'none')
        if (state.repositoryLoadGeneration !== repositoryLoadGeneration) return false
        if (result === null) return false
        if (result.status === 'error') throw result.error
        if (!isStack(result.data) || result.data.id !== stack.id || result.data.displayName !== name) throw malformedPayloadError()
        await this.afterMutation(repoPath)
        await this.reload(repoPath)
        if (state.loadState !== 'ready') return false
        const renamed = state.stacks.some((candidate) => candidate.id === stack.id && candidate.displayName === name)
        if (renamed) {
          useMessagesStore().dismissKey(STACK_VIEW_MESSAGE_IDENTITY.name(repoPath, stack.id))
          useMessagesStore().dismissKey(`stack-rename:${repoPath}:${stack.id}`)
        }
        return renamed
      } catch (reason: unknown) {
        if (state.repositoryLoadGeneration !== repositoryLoadGeneration) return false
        const error = stackIpcError(reason)
        recordRepositoryUnavailable(state, error)
        useMessagesStore().add({ key: `stack-rename:${repoPath}:${stack.id}`, severity: 'error',
          failure: { kind: STACK_VIEW_MESSAGE_IDENTITY.renameKind, code: error.code, repository: repoPath },
          source: STACK_VIEW_COPY.renameStack, text: STACK_VIEW_COPY.renameFailed,
          detail: stackRefusalMessage(error) })
        return false
      } finally {
        state.renameBusy = false
      }
    },
    async readBranchSummaries(repoPath: string, stack: Stack): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const repositoryGeneration = this.generations[repoPath]
      const key = JSON.stringify([repoPath, stack.id])
      const generation = (this.branchSummaryGenerations[key] ?? 0) + 1
      this.branchSummaryGenerations[key] = generation
      const repositoryLoadGeneration = state.repositoryLoadGeneration
      state.branchSummaryState = 'loading'
      state.branchSummaries = []
      state.branchSummaryError = null
      try {
        const result = await retryStackRequest(() => commands.readStackBranchSummaries(repoPath, stack),
          () => this.branchSummaryGenerations[key] === generation && this.generations[repoPath] === repositoryGeneration
            && state.selectedStackId === stack.id && state.repositoryLoadGeneration === repositoryLoadGeneration
            && state.discoveryState === 'available')
        if (this.branchSummaryGenerations[key] !== generation || this.generations[repoPath] !== repositoryGeneration
          || state.selectedStackId !== stack.id || state.repositoryLoadGeneration !== repositoryLoadGeneration
          || state.discoveryState !== 'available') return
        if (result === null) return
        if (result.status === 'error') throw result.error
        if (!isStackBranchSummaryList(result.data, stack)) throw malformedPayloadError()
        state.branchSummaries = result.data
        for (const row of result.data) {
          const binding = stack.nodes.find(node => node.branchName === row.branchName)?.providerBinding
          const detail = row.unavailable === null ? null : STACK_BRANCH_UNAVAILABLE_COPY[row.unavailable]
          if (detail === null && (binding === null || binding === undefined || row.pullRequest !== null && !row.pullRequest.stale)) {
            useMessagesStore().dismissKey(`stack-branch-summary:${repoPath}:${stack.id}:${row.branchName}`)
            continue
          }
          useMessagesStore().add({ key: `stack-branch-summary:${repoPath}:${stack.id}:${row.branchName}`,
            identity: { kind: STACK_MESSAGE_KIND.branchSummary, subject: JSON.stringify([repoPath, stack.id, row.branchName]) },
            failure: { kind: STACK_MESSAGE_KIND.branchSummary, repository: repoPath },
            severity: 'warning', source: STACK_ROW_COPY.summary,
            text: detail ?? STACK_ROW_COPY.prUnavailable, detail: row.branchName })
        }
        state.branchSummaryState = 'ready'
        state.lastRefreshedAt = Date.now()
        resolveStackFailure(repoPath, `branch-summary:${stack.id}`)
      } catch (reason: unknown) {
        if (this.branchSummaryGenerations[key] !== generation || this.generations[repoPath] !== repositoryGeneration
          || state.selectedStackId !== stack.id || state.repositoryLoadGeneration !== repositoryLoadGeneration
          || state.discoveryState !== 'available') return
        state.branchSummaryError = stackIpcError(reason)
        recordRepositoryUnavailable(state, state.branchSummaryError)
        state.branchSummaryState = 'error'
        publishStackFailure(repoPath, `branch-summary:${stack.id}`, STACK_ROW_COPY.branchDetailsLoading,
          state.branchSummaryError, { label: BACKGROUND_TASK_COPY.retry,
            disabled: () => state.selectedStackId !== stack.id || state.discoveryState !== 'available',
            run: () => this.readBranchSummaries(repoPath, stack) })
      }
    },
    async adoptBranchTip(repoPath: string, stack: Stack, branchName: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      const row = state.branchSummaries.find((candidate) => candidate.branchName === branchName)
      const node = stack.nodes.find((candidate) => candidate.branchName === branchName)
      const outcome = state.reconciliationByStack[stack.id]?.find((entry) => entry.branchName === branchName)?.outcome.kind
      if (state.branchActionBusy !== null || state.selectedStackId !== stack.id || row?.canAdoptTip !== true ||
        row.tipOid === null || node === undefined || (outcome !== 'tipMovedExternally' && outcome !== 'parentMovedAndTipMovedExternally')) return false
      const observedTip = row.tipOid
      state.branchActionBusy = branchName
      try {
        const changed: Stack = { ...stack, nodes: stack.nodes.map((candidate) =>
          candidate.branchName === branchName ? { ...candidate, tipOid: observedTip } : candidate) }
        const result = await retryStackRequest(() => commands.updateStack(repoPath, changed, null),
          () => state.branchActionBusy === branchName && state.selectedStackId === stack.id, 'none')
        if (result === null) return false
        if (result.status === 'error') throw result.error
        if (!isStack(result.data) || result.data.id !== stack.id ||
          result.data.nodes.find((candidate) => candidate.branchName === branchName)?.tipOid !== observedTip) throw malformedPayloadError()
        await this.afterMutation(repoPath)
        await this.reload(repoPath)
        resolveStackFailure(repoPath, `adopt:${branchName}`)
        return true
      } catch (reason: unknown) {
        publishStackFailure(repoPath, `adopt:${branchName}`, STACK_ROW_COPY.summary, toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.branchActionBusy = null
      }
    },
    repoState(repoPath: string): StackRepoState {
      const existing = this.repos[repoPath]
      if (existing !== undefined) return existing
      this.repos[repoPath] = initialRepoState()
      return this.repos[repoPath]
    },
    async afterMutation(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      this.invalidateSubmissionPreview(repoPath)
      state.preview = null
      state.previewState = 'idle'
      this.previewGenerations[repoPath] = (this.previewGenerations[repoPath] ?? 0) + 1
      state.upstreamMergeChecked.clear()
      state.submissionPreview = null
      state.submissionPreviewState = 'idle'
      const repository = useRepositoryStore()
      const tabId = Object.keys(repository.tabStates).find((candidate) => repository.tabStates[candidate].repoPath === repoPath) ?? null
      await repository.refreshRepository(tabId)
    },
    selectStack(repoPath: string, stackId: string | null): void {
      const state = this.repoState(repoPath)
      this.invalidateSubmissionPreview(repoPath)
      state.selectedStackId = stackId
      state.branchSummaries = []
      state.branchSummaryState = 'idle'
      state.branchSummaryError = null
      state.operation = stackId === null ? null : state.operationsByStack[stackId]?.[0] ?? null
      state.selectedPauseBranch = null
      state.preview = null
      state.previewState = 'idle'
      state.submissionPreviewState = 'idle'
      state.submissionPreview = null
      state.submissionReceipt = null
      state.restore = stackId === null ? null : state.restoresByStack[stackId] ?? null
      state.restoreError = null
      state.restoreAttemptOperationId = null
      state.joinNavigation = {}
      this.previewGenerations[repoPath] = (this.previewGenerations[repoPath] ?? 0) + 1
    },
    invalidateSubmissionPreview(repoPath: string): void {
      const identityKey = this.activeSubmissionPreviewKeys[repoPath]
      if (identityKey === undefined || identityKey === null) return
      this.submissionPreviewGenerations[identityKey] = (this.submissionPreviewGenerations[identityKey] ?? 0) + 1
      const taskId = this.submissionPreviewTaskIds[identityKey]
      if (taskId !== undefined) useBackgroundTasksStore().abandon(taskId)
      delete this.submissionPreviewTaskIds[identityKey]
      this.activeSubmissionPreviewKeys[repoPath] = null
    },
    rememberOperations(repoPath: string, operations: readonly StackOperation[]): void {
      const state = this.repoState(repoPath)
      for (const operation of operations) {
        const history = state.operationsByStack[operation.stackId] ?? []
        const known = history.find((entry) => entry.id === operation.id)
        if (known !== undefined && known.updatedAtUnixMs > operation.updatedAtUnixMs) continue
        state.operationsByStack[operation.stackId] = [...history.filter((entry) => entry.id !== operation.id), operation]
          .sort((a, b) => b.updatedAtUnixMs - a.updatedAtUnixMs)
          .slice(0, STACK_OPERATION_HISTORY_LIMIT)
      }
    },
    recordOperation(repoPath: string, operation: StackOperation): void {
      const state = this.repoState(repoPath)
      this.rememberOperations(repoPath, [operation])
      if (state.selectedStackId === null || state.selectedStackId === operation.stackId) {
        state.operation = operation
      }
    },
    selectRecovery(repoPath: string, candidate: StackOperation): void {
      const state = this.repoState(repoPath)
      if (!state.stacks.some((stack) => stack.id === candidate.stackId)) return
      this.selectStack(repoPath, candidate.stackId)
      state.operation = candidate
      state.selectedPauseBranch = candidate.state.kind === 'paused'
        ? candidate.state.pauses[0]?.branchName ?? null
        : null
    },
    async adoptCandidate(repoPath: string, candidateId: string, intoStackId: string | null): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.adoptionBusy || !state.discoveryCandidates.some((candidate) =>
        candidate.stack.id === candidateId && (intoStackId === null
          ? candidate.overlappingStackIds.length === 0
          : candidate.overlappingStackIds.length === 1 && candidate.overlappingStackIds[0] === intoStackId))) return false
      state.adoptionBusy = true
      state.adoptionError = null
      const observedGeneration = this.generations[repoPath]
      try {
        const result = await retryStackRequest(() => commands.adoptStackCandidate(repoPath, candidateId, intoStackId),
          () => state.adoptionBusy && this.generations[repoPath] === observedGeneration, 'none')
        if (this.generations[repoPath] !== observedGeneration) return false
        if (result === null) return false
        if (result.status === 'error') {
          state.adoptionError = result.error
          publishStackFailure(repoPath, `adopt:${candidateId}`, STACK_COPY.discoveryAdopt, result.error)
          return false
        }
        const reloading = this.load(repoPath)
        const reloadGeneration = this.generations[repoPath]
        await reloading
        if (this.generations[repoPath] !== reloadGeneration || state.loadState !== 'ready'
          || !state.stacks.some(stack => stack.id === result.data.id)) return false
        this.selectStack(repoPath, result.data.id)
        resolveStackFailure(repoPath, `adopt:${candidateId}`)
        return true
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== observedGeneration) return false
        state.adoptionError = toIpcError(reason, STACK_COPY.ipcFailed)
        publishStackFailure(repoPath, `adopt:${candidateId}`, STACK_COPY.discoveryAdopt, state.adoptionError)
        return false
      } finally {
        state.adoptionBusy = false
      }
    },
    async load(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      this.ensureOverlapListener()
      const generation = (this.generations[repoPath] ?? 0) + 1
      this.generations[repoPath] = generation
      state.loadState = 'loading'
      state.loadError = null
      try {
        const result = await retryStackRequest(() => commands.listStacksForRepository(repoPath),
          () => this.generations[repoPath] === generation)
        if (result === null) return
        if (result.status === 'error') {
          state.loadError = result.error
          recordRepositoryUnavailable(state, result.error)
          state.loadState = 'error'
          publishStackFailure(repoPath, 'load', STACK_COPY.loading, result.error, stackLoadRetry(repoPath))
          state.stacks = []
          state.discoveryCandidates = []
          if (!REPOSITORY_GONE_ERROR_CODES.has(result.error.code)) this.selectStack(repoPath, null)
          return
        }
        const listing: unknown = result.data
        if (!isStackListingPayload(listing)) {
          state.loadError = malformedPayloadError()
          state.loadState = 'error'
          publishStackFailure(repoPath, 'load', STACK_COPY.loading, state.loadError, stackLoadRetry(repoPath))
          state.discoveryState = 'repositoryUnavailable'
          state.stacks = []
          state.discoveryCandidates = []
          this.selectStack(repoPath, null)
          return
        }
        state.stacks = listing.stacks
        state.discoveryCandidates = listing.candidates
        const rejectedKeys = new Set(listing.rejected.map(rejected => `stack-discovery:${repoPath}:${rejected.branchNames.join(',')}`))
        const discoveryMessages = useMessagesStore()
        for (const item of discoveryMessages.items.filter(message => message.identity.kind === 'stack-discovery'
          && message.key.startsWith(`stack-discovery:${repoPath}:`) && message.key !== `stack-discovery:${repoPath}:repository`)) {
          if (!rejectedKeys.has(item.key)) discoveryMessages.dismissKey(item.key)
        }
        for (const rejected of listing.rejected) useMessagesStore().add({
          key: `stack-discovery:${repoPath}:${rejected.branchNames.join(',')}`,
          identity: { kind: STACK_MESSAGE_KIND.discovery, subject: `${repoPath}:${rejected.branchNames.join(',')}` },
          failure: { kind: STACK_MESSAGE_KIND.discovery, repository: repoPath },
          severity: 'warning', source: STACK_COPY.discoveryRejected, text: rejected.reason,
          detail: rejected.branchNames.join(', '),
        })
        state.discoveryState = listing.discoveryState
        if (listing.discoveryState === 'repositoryUnavailable') useMessagesStore().add({
          key: `stack-discovery:${repoPath}:repository`,
          identity: { kind: STACK_MESSAGE_KIND.discovery, subject: `${repoPath}:repository` },
          failure: { kind: STACK_MESSAGE_KIND.discovery, repository: repoPath },
          severity: 'warning', source: STACK_COPY.discoveryCandidates,
          text: STACK_COPY.discoveryRepositoryUnavailable,
        })
        else useMessagesStore().dismissKey(`stack-discovery:${repoPath}:repository`)
        state.loadState = 'ready'
        resolveStackFailure(repoPath, 'load')
        state.repositoryUnavailableError = null
        state.reconciliationPending = {}
        state.branchSummaryState = 'idle'
        state.branchSummaries = []
        state.branchSummaryError = null
        if (state.createError !== null && REPOSITORY_GONE_ERROR_CODES.has(state.createError.code)) state.createError = null
        for (const [stackId, error] of Object.entries(state.reconciliationErrors)) {
          if (REPOSITORY_GONE_ERROR_CODES.has(error.code)) delete state.reconciliationErrors[stackId]
        }
        if (state.discoveryState === 'available') void this.refreshOverlaps(repoPath)
        else {
          this.selectStack(repoPath, state.selectedStackId)
          state.overlapReport = null
          this.overlapGenerations[repoPath] = (this.overlapGenerations[repoPath] ?? 0) + 1
          state.reconciliationByStack = {}
          state.reconciliationErrors = {}
          state.reconciliationPending = {}
          state.lastRefreshedAt = null
          state.upstreamMergeBanner = null
          state.upstreamMergeError = null
          state.upstreamMergeChecked.clear()
          state.upstreamMergeScanIncomplete = false
          state.joinNavigation = {}
          this.joinGenerations[repoPath] = (this.joinGenerations[repoPath] ?? 0) + 1
          state.incompleteOperations = []
          state.recoverableOperations = []
          state.importDetection = { kind: 'none' }
          state.importDetectionError = null
          state.importDetectionBusy = false
          this.importDetectionGenerations[repoPath] = (this.importDetectionGenerations[repoPath] ?? 0) + 1
        }
        if (!listing.stacks.some((stack) => stack.id === state.selectedStackId)) this.selectStack(repoPath, listing.stacks[0]?.id ?? null)
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== generation) return
        state.loadError = stackIpcError(reason)
        recordRepositoryUnavailable(state, state.loadError)
        state.loadState = 'error'
        publishStackFailure(repoPath, 'load', STACK_COPY.loading, state.loadError, stackLoadRetry(repoPath))
        state.stacks = []
        state.discoveryCandidates = []
        if (!REPOSITORY_GONE_ERROR_CODES.has(state.loadError.code)) this.selectStack(repoPath, null)
      } finally {
        if (this.generations[repoPath] === generation) state.repositoryLoadGeneration += 1
      }
    },
    async reload(repoPath: string, revision?: number): Promise<void> {
      let flights = reloadFlights.get(this)
      if (flights === undefined) {
        flights = new Map()
        reloadFlights.set(this, flights)
      }
      const running = flights.get(repoPath)
      if (running !== undefined) return running
      const task = (async () => {
        this.reloading[repoPath] = true
        try {
          await this.load(repoPath)
          const state = this.repoState(repoPath)
          if (state.loadState !== 'ready') return
          if (state.discoveryState !== 'available') {
            delete this.revisions[repoPath]
            return
          }
          let currentRevision = revision
          if (currentRevision === undefined) {
            const generation = this.generations[repoPath]
            const result = await retryStackRequest(() => commands.stackRevision(repoPath),
              () => this.generations[repoPath] === generation)
            if (result === null) return
            if (result.status === 'error') throw result.error
            currentRevision = result.data
          }
          if (typeof currentRevision !== 'number' || !Number.isSafeInteger(currentRevision) || currentRevision < 0) throw malformedPayloadError()
          this.revisions[repoPath] = currentRevision
          const selected = state.stacks.find((stack) => stack.id === state.selectedStackId)
          if (selected !== undefined) await this.reconcile(repoPath, selected)
          resolveStackFailure(repoPath, 'reload')
        } catch (reason: unknown) {
          const state = this.repoState(repoPath)
          state.loadError = stackIpcError(reason)
          recordRepositoryUnavailable(state, state.loadError)
          state.loadState = 'error'
          publishStackFailure(repoPath, 'reload', STACK_COPY.loading, state.loadError)
        } finally {
          delete this.reloading[repoPath]
        }
      })()
      flights.set(repoPath, task)
      try {
        await task
      } finally {
        if (flights.get(repoPath) === task) flights.delete(repoPath)
      }
    },
    async reconcile(repoPath: string, stack: Stack): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const repositoryGeneration = this.generations[repoPath]
      const key = JSON.stringify([repoPath, stack.id])
      const generation = (this.reconciliationGenerations[key] ?? 0) + 1
      this.reconciliationGenerations[key] = generation
      const repositoryLoadGeneration = state.repositoryLoadGeneration
      delete state.reconciliationByStack[stack.id]
      state.reconciliationPending[stack.id] = true
      delete state.reconciliationErrors[stack.id]
      try {
        const result = await retryStackRequest(() => commands.reconcileStack(repoPath, stack),
          () => this.reconciliationGenerations[key] === generation && this.generations[repoPath] === repositoryGeneration
            && state.repositoryLoadGeneration === repositoryLoadGeneration && state.discoveryState === 'available')
        if (this.reconciliationGenerations[key] !== generation || this.generations[repoPath] !== repositoryGeneration
          || state.repositoryLoadGeneration !== repositoryLoadGeneration || state.discoveryState !== 'available') return
        if (result === null) return
        if (result.status === 'error') {
          state.reconciliationErrors[stack.id] = result.error
          recordRepositoryUnavailable(state, result.error)
          publishStackFailure(repoPath, `reconcile:${stack.id}`, STACK_ROW_COPY.checkingStates, result.error)
          return
        }
        if (!isStackReconciliation(result.data, stack)) {
          state.reconciliationErrors[stack.id] = malformedPayloadError()
          publishStackFailure(repoPath, `reconcile:${stack.id}`, STACK_ROW_COPY.checkingStates, state.reconciliationErrors[stack.id])
          return
        }
        delete state.reconciliationErrors[stack.id]
        state.reconciliationByStack[stack.id] = result.data
        resolveStackFailure(repoPath, `reconcile:${stack.id}`)
        for (const row of result.data) if (row.outcome.kind === 'inSync') {
          useMessagesStore().dismissKey(`stack-reconciliation:${repoPath}:${stack.id}:${row.branchName}`)
        }
        for (const row of result.data) if (row.outcome.kind !== 'inSync') useMessagesStore().add({
          key: `stack-reconciliation:${repoPath}:${stack.id}:${row.branchName}`,
          identity: { kind: STACK_MESSAGE_KIND.reconciliation, subject: JSON.stringify([repoPath, stack.id, row.branchName]) },
          failure: { kind: STACK_MESSAGE_KIND.reconciliation, repository: repoPath },
          severity: 'warning', source: STACK_ROW_COPY.summary,
          text: STACK_ROW_COPY[row.outcome.kind], detail: row.branchName,
        })
      } catch (reason: unknown) {
        if (this.reconciliationGenerations[key] !== generation || this.generations[repoPath] !== repositoryGeneration
          || state.repositoryLoadGeneration !== repositoryLoadGeneration || state.discoveryState !== 'available') return
        state.reconciliationErrors[stack.id] = stackIpcError(reason)
        recordRepositoryUnavailable(state, state.reconciliationErrors[stack.id])
        publishStackFailure(repoPath, `reconcile:${stack.id}`, STACK_ROW_COPY.checkingStates, state.reconciliationErrors[stack.id])
      } finally {
        if (this.reconciliationGenerations[key] === generation && state.repositoryLoadGeneration === repositoryLoadGeneration) {
          delete state.reconciliationPending[stack.id]
        }
      }
    },
    async previewRestack(repoPath: string, stack: Stack, rootBranch: string | null = null): Promise<boolean> {
      const state = this.repoState(repoPath)
      const generation = (this.previewGenerations[repoPath] ?? 0) + 1
      this.previewGenerations[repoPath] = generation
      state.previewState = 'loading'
      const failureSubject = `preview:${JSON.stringify([stack.id, rootBranch])}`
      try {
        const result = await retryStackRequest(() => commands.previewStackRestack(repoPath, stack, rootBranch),
          () => this.previewGenerations[repoPath] === generation)
        if (this.previewGenerations[repoPath] !== generation) return false
        if (result === null) return false
        if (result.status === 'error') {
          publishStackFailure(repoPath, failureSubject, STACK_COPY.operationHistory, result.error)
          state.previewState = 'error'
          return false
        }
        if (!isStackPreview(result.data) || result.data.stackId !== stack.id || result.data.rootBranch !== rootBranch) {
          publishStackFailure(repoPath, failureSubject, STACK_COPY.operationHistory, malformedPayloadError())
          state.previewState = 'error'
          return false
        }
        state.preview = result.data
        state.previewState = 'ready'
        resolveStackFailure(repoPath, failureSubject)
        return true
      } catch (reason: unknown) {
        if (this.previewGenerations[repoPath] !== generation) return false
        publishStackFailure(repoPath, failureSubject, STACK_COPY.operationHistory, toIpcError(reason, STACK_COPY.ipcFailed))
        state.previewState = 'error'
        return false
      }
    },
    async previewSubmission(repoPath: string, stack: Stack, rootBranch: string | null = null): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.submissionBusy || state.selectedStackId !== stack.id) return false
      this.invalidateSubmissionPreview(repoPath)
      const identityKey = submissionPreviewIdentity(repoPath, stack.id, rootBranch)
      const generation = (this.submissionPreviewGenerations[identityKey] ?? 0) + 1
      this.submissionPreviewGenerations[identityKey] = generation
      this.activeSubmissionPreviewKeys[repoPath] = identityKey
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.begin({ phase: 'running', kind: 'stack-submission-preview', repoPath,
        subject: stack.id, identityKey,
        cancel: () => this.cancelSubmissionPreview(repoPath, stack.id, rootBranch) })
      this.submissionPreviewTaskIds[identityKey] = taskId
      state.submissionPreviewState = 'loading'
      state.submissionPreview = null
      state.submissionReceipt = null
      const current = (): boolean => this.activeSubmissionPreviewKeys[repoPath] === identityKey &&
        this.submissionPreviewGenerations[identityKey] === generation && state.selectedStackId === stack.id
      const settleTask = (): void => {
        if (this.submissionPreviewTaskIds[identityKey] !== taskId) return
        delete this.submissionPreviewTaskIds[identityKey]
        tasks.settle(taskId)
      }
      const failTask = (error: IpcError): void => {
        if (this.submissionPreviewTaskIds[identityKey] !== taskId) return
        delete this.submissionPreviewTaskIds[identityKey]
        tasks.fail(taskId, stackRefusalMessage(error), null, false, error.code)
      }
      try {
        const result = await retryStackRequest(
          () => commands.previewStackSubmission({ repoPath, stackId: stack.id, rootBranch }), current)
        if (!current()) return false
        if (result === null) return false
        if (result.status === 'error') {
          state.submissionPreviewState = 'error'
          failTask(result.error)
          publishSubmissionPreviewFailure(repoPath, stack.id, rootBranch, result.error)
          return false
        }
        if (!isSubmissionPreview(result.data, stack) || result.data.stackId !== stack.id || result.data.rootBranch !== rootBranch) {
          const error = malformedPayloadError()
          state.submissionPreviewState = 'error'
          failTask(error)
          publishSubmissionPreviewFailure(repoPath, stack.id, rootBranch, error)
          return false
        }
        state.submissionPreview = result.data
        const selectedBranches = new Set(result.data.layersBottomToTop.map(layer => layer.branchName))
        const warningPrefix = `stack-submission-preview:${JSON.stringify([repoPath, stack.id, rootBranch])}:`
        const edges = result.data.providerProjection.unprojectedEdges.filter(edge => rootBranch === null || selectedBranches.has(edge.childBranch))
        const overrides = result.data.providerProjection.rejectedOverrides.filter(override => rootBranch === null || selectedBranches.has(override.forkBranch))
        const warningKeys = new Set([
          ...edges.map(edge => `${warningPrefix}edge:${JSON.stringify([edge.childBranch, edge.parentBranch])}`),
          ...overrides.map(override => `${warningPrefix}override:${JSON.stringify([override.forkBranch, override.nativeChildBranch])}`),
        ])
        for (const item of useMessagesStore().items.filter(message => message.key.startsWith(warningPrefix))) {
          if (!warningKeys.has(item.key)) useMessagesStore().dismissKey(item.key)
        }
        for (const edge of edges) useMessagesStore().add({
          key: `${warningPrefix}edge:${JSON.stringify([edge.childBranch, edge.parentBranch])}`,
          identity: { kind: STACK_MESSAGE_KIND.submissionPreview, subject: JSON.stringify([repoPath, stack.id, rootBranch, 'edge', edge.childBranch, edge.parentBranch]) },
          failure: { kind: STACK_MESSAGE_KIND.submissionPreview, repository: repoPath },
          severity: 'warning', source: STACK_COPY.submissionPreviewHeading,
          text: STACK_UNPROJECTED_LABELS[edge.reason], detail: `${edge.childBranch} → ${edge.parentBranch}`,
        })
        for (const override of overrides) useMessagesStore().add({
          key: `${warningPrefix}override:${JSON.stringify([override.forkBranch, override.nativeChildBranch])}`,
          identity: { kind: STACK_MESSAGE_KIND.submissionPreview, subject: JSON.stringify([repoPath, stack.id, rootBranch, 'override', override.forkBranch, override.nativeChildBranch]) },
          failure: { kind: STACK_MESSAGE_KIND.submissionPreview, repository: repoPath },
          severity: 'warning', source: STACK_COPY.submissionPreviewHeading,
          text: STACK_OVERRIDE_REJECTION_LABELS[override.reason], detail: `${override.forkBranch} → ${override.nativeChildBranch}`,
        })
        state.submissionPreviewState = 'ready'
        useMessagesStore().dismissKey(submissionPreviewFailureKey(repoPath, stack.id, rootBranch))
        settleTask()
        return true
      } catch (reason: unknown) {
        if (!current()) return false
        const error = toIpcError(reason, STACK_COPY.ipcFailed)
        state.submissionPreviewState = 'error'
        failTask(error)
        publishSubmissionPreviewFailure(repoPath, stack.id, rootBranch, error)
        return false
      }
    },
    cancelSubmissionPreview(repoPath: string, stackId?: string, rootBranch?: string | null): void {
      const state = this.repoState(repoPath)
      const identityKey = stackId === undefined ? this.activeSubmissionPreviewKeys[repoPath]
        : submissionPreviewIdentity(repoPath, stackId, rootBranch ?? null)
      if (identityKey === undefined || identityKey === null || this.activeSubmissionPreviewKeys[repoPath] !== identityKey) return
      this.submissionPreviewGenerations[identityKey] = (this.submissionPreviewGenerations[identityKey] ?? 0) + 1
      const taskId = this.submissionPreviewTaskIds[identityKey]
      if (taskId !== undefined) useBackgroundTasksStore().abandon(taskId)
      delete this.submissionPreviewTaskIds[identityKey]
      this.activeSubmissionPreviewKeys[repoPath] = null
      state.submissionPreview = null
      state.submissionPreviewState = 'idle'
    },
    async confirmSubmission(repoPath: string, preview: StackSubmissionPreview): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.submissionBusy || state.selectedStackId !== preview.stackId || state.submissionPreview !== preview ||
        state.submissionPreviewState !== 'ready' ||
        this.activeSubmissionPreviewKeys[repoPath] !== submissionPreviewIdentity(repoPath, preview.stackId, preview.rootBranch ?? null)) return false
      state.submissionBusy = true
      try {
        const request = { repoPath, preview }
        const result = await retryStackRequest(async () => commands.confirmStackSubmission(
          request,
          await newJobId(STACK_JOB_SUBMISSION_PREFIX),
        ), () => state.submissionPreview === preview && state.submissionPreviewState === 'ready', 'none')
        if (result === null) return false
        if (result.status === 'error') {
          publishSubmissionFailure(repoPath, preview.stackId, result.error.message, undefined, result.error.code)
          state.submissionPreview = null
          state.submissionPreviewState = 'idle'
          return false
        }
        if (!isSubmissionReceipt(result.data)) {
          publishSubmissionFailure(repoPath, preview.stackId, malformedPayloadError().message)
          state.submissionPreview = null
          state.submissionPreviewState = 'idle'
          return false
        }
        state.submissionReceipt = result.data
        if (result.data.outcome.kind !== 'completed') publishSubmissionFailure(repoPath, preview.stackId,
          result.data.outcome.kind === 'rejected' ? STACK_COPY.submissionRejected : STACK_COPY.submissionUncertain,
          JSON.stringify(result.data.outcome))
        else useMessagesStore().dismissKey(`stack-submission:${JSON.stringify([repoPath, preview.stackId])}`)
        state.submissionPreview = null
        state.submissionPreviewState = 'idle'
        return true
      } catch (reason: unknown) {
        const error = toIpcError(reason, STACK_COPY.ipcFailed)
        publishSubmissionFailure(repoPath, preview.stackId, error.message, undefined, error.code)
        state.submissionPreview = null
        state.submissionPreviewState = 'idle'
        return false
      } finally {
        state.submissionBusy = false
      }
    },
    async recoverSubmission(repoPath: string, operationId: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.operationBusy) return false
      state.operationBusy = true
      try {
        const result = await retryStackRequest(() => commands.recoverUncertainStackSubmission(repoPath, operationId),
          () => state.operationBusy, 'lease')
        if (result === null) return false
        if (result.status === 'error') {
          publishSubmissionRecoveryFailure(repoPath, operationId, result.error)
          return false
        }
        if (!isStackOperation(result.data) || result.data.id !== operationId) {
          publishSubmissionRecoveryFailure(repoPath, operationId, malformedPayloadError())
          return false
        }
        this.recordOperation(repoPath, result.data)
        await this.loadRecoveries(repoPath)
        useMessagesStore().dismissKey(`stack-submission-recovery:${repoPath}:${operationId}`)
        return true
      } catch (reason: unknown) {
        publishSubmissionRecoveryFailure(repoPath, operationId,
          toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.operationBusy = false
      }
    },
    // NGG-379: the single mutating call on the clean restack path — invoked
    // by exactly one primary action. No dialog chain precedes this call.
    async applyRestack(repoPath: string, stack: Stack, preview: StackPreview): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.applyBusy) return false
      state.applyBusy = true
      try {
        const result = await retryStackRequest(async () => commands.applyStackRestack(repoPath, stack, preview,
          await newJobId(STACK_JOB_RESTACK_PREFIX)),
          () => state.applyBusy, 'lease')
        if (result === null) return false
        if (result.status === 'error') {
          publishStackFailure(repoPath, 'apply', STACK_COPY.operationHistory, result.error)
          if (isRestackPreviewStaleRefusal(result.error)) {
            state.preview = null
            state.previewState = 'idle'
          }
          return false
        }
        if (!isStackOperation(result.data)) {
          publishStackFailure(repoPath, 'apply', STACK_COPY.operationHistory, malformedPayloadError())
          return false
        }
        this.recordOperation(repoPath, result.data)
        delete state.restoresByStack[result.data.stackId]
        state.preview = null
        state.previewState = 'idle'
        if (state.selectedStackId === null || state.selectedStackId === result.data.stackId) {
          state.restore = null
          state.restoreError = null
        }
        await this.load(repoPath)
        await this.loadRestorePoints(repoPath)
        await this.afterMutation(repoPath)
        resolveStackFailure(repoPath, 'apply')
        return true
      } catch (reason: unknown) {
        publishStackFailure(repoPath, 'apply', STACK_COPY.operationHistory, toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.applyBusy = false
      }
    },
    async continueNode(repoPath: string, operationId: string, branchName: string): Promise<boolean> {
      return this.runOperationStep(repoPath, async () => commands.continueStackRestack(repoPath, operationId, branchName, await newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async skipNode(repoPath: string, operationId: string, branchName: string): Promise<boolean> {
      return this.runOperationStep(repoPath, async () => commands.skipStackRestackNode(repoPath, operationId, branchName, await newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async abortOperation(repoPath: string, operationId: string): Promise<boolean> {
      return this.runOperationStep(repoPath, async () => commands.abortStackRestack(repoPath, operationId, await newJobId(STACK_JOB_RESTACK_PREFIX)))
    },
    async restoreBackup(repoPath: string, operationId: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.restoreBusy) return false
      state.restoreBusy = true
      state.restoreError = null
      state.restoreAttemptOperationId = operationId
      try {
        const result = await retryStackRequest(async () => commands.restoreStackBackup(repoPath, operationId,
          await newJobId(STACK_JOB_RESTORE_PREFIX)), () => state.restoreBusy, 'none')
        if (result === null) return false
        if (result.status === 'error') {
          state.restoreError = result.error
          publishRestoreFailure(repoPath, operationId, result.error)
          return false
        }
        if (!isStackBackupRestore(result.data)) {
          state.restoreError = malformedPayloadError()
          publishRestoreFailure(repoPath, operationId, state.restoreError)
          return false
        }
        const point = state.restorePoints.find((entry) => entry.operationId === operationId)
        const expectedStackId = point?.stackId ?? (state.operation?.id === operationId ? state.operation.stackId : null)
        if (result.data.operationId !== operationId || (expectedStackId !== null && result.data.stackId !== expectedStackId)) {
          state.restoreError = malformedPayloadError()
          publishRestoreFailure(repoPath, operationId, state.restoreError)
          return false
        }
        state.restoresByStack[result.data.stackId] = result.data
        if (state.selectedStackId === null || state.selectedStackId === result.data.stackId) state.restore = result.data
        state.restoreAttemptOperationId = null
        state.preview = null
        state.previewState = 'idle'
        await this.load(repoPath)
        if (state.loadState === 'error') state.restore = result.data
        await this.loadRecoveries(repoPath)
        await this.loadRestorePoints(repoPath)
        await this.afterMutation(repoPath)
        const moved = result.data.restoredRefs.filter(entry => entry.restoredOid !== entry.revertedOid).length
        publishRestoreOutcome(repoPath, operationId, moved === 0 ? STACK_COPY.undoRestoredNone : STACK_COPY.undoRestored(moved), state.loadState === 'error')
        return true
      } catch (reason: unknown) {
        state.restoreError = toIpcError(reason, STACK_COPY.ipcFailed)
        publishRestoreFailure(repoPath, operationId, state.restoreError)
        return false
      } finally {
        state.restoreBusy = false
      }
    },
    // see NGG-426: the explicit way out of a half-applied undo; it moves no ref
    // and discards only the worktree the engine reports as stale.
    async refreshStaleCheckouts(repoPath: string, operationId: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.checkoutRefreshBusy) return false
      state.checkoutRefreshBusy = true
      try {
        const result = await retryStackRequest(async () => commands.refreshStackRestoreCheckouts(repoPath,
          operationId, await newJobId(STACK_JOB_RESTORE_PREFIX)), () => state.checkoutRefreshBusy, 'none')
        if (result === null) return false
        if (result.status === 'error') {
          publishStackFailure(repoPath, `checkout-refresh:${operationId}`, STACK_COPY.refreshCheckout, result.error)
          return false
        }
        if (!isStackCheckoutRefresh(result.data)) {
          publishStackFailure(repoPath, `checkout-refresh:${operationId}`, STACK_COPY.refreshCheckout, malformedPayloadError())
          return false
        }
        const point = state.restorePoints.find((entry) => entry.operationId === operationId)
        const expectedStackId = point?.stackId ?? (state.operation?.id === operationId ? state.operation.stackId : null)
        if (result.data.operationId !== operationId || (expectedStackId !== null && result.data.stackId !== expectedStackId)) {
          publishStackFailure(repoPath, `checkout-refresh:${operationId}`, STACK_COPY.refreshCheckout, malformedPayloadError())
          return false
        }
        state.restoreError = null
        state.restoreAttemptOperationId = null
        await this.load(repoPath)
        await this.loadRecoveries(repoPath)
        await this.loadRestorePoints(repoPath)
        await this.afterMutation(repoPath)
        resolveStackFailure(repoPath, `checkout-refresh:${operationId}`)
        useMessagesStore().add({ key: `stack:checkout-refresh:${repoPath}:${operationId}`, severity: 'info',
          source: STACK_COPY.refreshCheckout, text: STACK_COPY.refreshCheckoutDone(result.data.refreshedCheckouts.length) })
        return true
      } catch (reason: unknown) {
        publishStackFailure(repoPath, `checkout-refresh:${operationId}`, STACK_COPY.refreshCheckout, toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.checkoutRefreshBusy = false
      }
    },
    async runOperationStep(repoPath: string, call: () => ReturnType<typeof commands.continueStackRestack>): Promise<boolean> {
      const state = this.repoState(repoPath)
      if (state.operationBusy) return false
      state.operationBusy = true
      try {
        const result = await retryStackRequest(call, () => state.operationBusy, 'none')
        if (result === null) return false
        if (result.status === 'error') {
          publishStackFailure(repoPath, 'operation', STACK_COPY.operationHistory, result.error)
          return false
        }
        if (!isStackOperation(result.data)) {
          publishStackFailure(repoPath, 'operation', STACK_COPY.operationHistory, malformedPayloadError())
          return false
        }
        this.recordOperation(repoPath, result.data)
        state.preview = null
        state.previewState = 'idle'
        await this.load(repoPath)
        await this.loadRecoveries(repoPath)
        await this.loadRestorePoints(repoPath)
        await this.afterMutation(repoPath)
        resolveStackFailure(repoPath, 'operation')
        return true
      } catch (reason: unknown) {
        publishStackFailure(repoPath, 'operation', STACK_COPY.operationHistory, toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.operationBusy = false
      }
    },
    selectPause(repoPath: string, branchName: string | null): void {
      this.repoState(repoPath).selectedPauseBranch = branchName
    },
    async loadRestorePoints(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      const generation = (this.restorePointGenerations[repoPath] ?? 0) + 1
      this.restorePointGenerations[repoPath] = generation
      state.restorePointLoadState = 'loading'
      state.restorePointError = null
      state.restorePointOperationErrors = {}
      state.restorePoints = []
      try {
        const result = await retryStackRequest(() => commands.listStackRestorePoints(repoPath),
          () => this.restorePointGenerations[repoPath] === generation)
        if (this.restorePointGenerations[repoPath] !== generation) return
        if (result === null) return
        if (result.status === 'error') {
          state.restorePointError = result.error
          state.restorePointLoadState = 'error'
          publishStackFailure(repoPath, 'restore-points', STACK_COPY.restorePointsLoading, result.error,
            { label: BACKGROUND_TASK_COPY.retry, run: () => this.loadRestorePoints(repoPath) })
          return
        }
        if (!isStackRestorePointList(result.data)) {
          state.restorePointError = malformedPayloadError()
          state.restorePointLoadState = 'error'
          publishStackFailure(repoPath, 'restore-points', STACK_COPY.restorePointsLoading, state.restorePointError,
            { label: BACKGROUND_TASK_COPY.retry, run: () => this.loadRestorePoints(repoPath) })
          return
        }
        state.restorePoints = [...result.data].sort((left, right) => {
          if (left.writtenAtUnixMs === null && right.writtenAtUnixMs !== null) return 1
          if (right.writtenAtUnixMs === null && left.writtenAtUnixMs !== null) return -1
          if (left.writtenAtUnixMs !== null && right.writtenAtUnixMs !== null
            && left.writtenAtUnixMs !== right.writtenAtUnixMs) {
            return right.writtenAtUnixMs - left.writtenAtUnixMs
          }
          return left.operationId.localeCompare(right.operationId)
        })
        for (const operationId of new Set(result.data.map((point) => point.operationId))) {
          try {
            const operation = await retryStackRequest(() => commands.getStackOperation(repoPath, operationId),
              () => this.restorePointGenerations[repoPath] === generation)
            if (this.restorePointGenerations[repoPath] !== generation) return
            if (operation === null) return
            if (operation.status === 'error') {
              state.restorePointOperationErrors[operationId] = operation.error
              continue
            }
            if (!isStackOperation(operation.data) || operation.data.id !== operationId
              || result.data.some((point) => point.operationId === operationId
                && point.stackId !== null && point.stackId !== operation.data.stackId)) {
              state.restorePointOperationErrors[operationId] = malformedPayloadError()
              continue
            }
            this.rememberOperations(repoPath, [operation.data])
            useMessagesStore().dismissKey(`stack-restore-point:${repoPath}:${operationId}`)
          } catch (reason: unknown) {
            if (this.restorePointGenerations[repoPath] !== generation) return
            state.restorePointOperationErrors[operationId] = toIpcError(reason, STACK_COPY.ipcFailed)
          }
        }
        if (this.restorePointGenerations[repoPath] !== generation) return
        for (const [operationId, error] of Object.entries(state.restorePointOperationErrors)) useMessagesStore().add({
          key: `stack-restore-point:${repoPath}:${operationId}`,
          identity: { kind: STACK_MESSAGE_KIND.restore, subject: JSON.stringify([repoPath, operationId]) },
          failure: { kind: STACK_MESSAGE_KIND.restore, code: error.code, repository: repoPath },
          severity: 'error', source: STACK_COPY.restorePointsLoading, text: stackRefusalMessage(error),
        })
        state.restorePointLoadState = 'ready'
        resolveStackFailure(repoPath, 'restore-points')
      } catch (reason: unknown) {
        if (this.restorePointGenerations[repoPath] !== generation) return
        state.restorePointError = toIpcError(reason, STACK_COPY.ipcFailed)
        state.restorePointLoadState = 'error'
        publishStackFailure(repoPath, 'restore-points', STACK_COPY.restorePointsLoading, state.restorePointError,
          { label: BACKGROUND_TASK_COPY.retry, run: () => this.loadRestorePoints(repoPath) })
      }
    },
    async loadRecoveries(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const repositoryGeneration = this.generations[repoPath]
      try {
        const [incomplete, recoverable] = await Promise.all([
          retryStackRequest(() => commands.listIncompleteStackOperations(repoPath),
            () => this.generations[repoPath] === repositoryGeneration && state.discoveryState === 'available'),
          retryStackRequest(() => commands.listRecoverableStackOperations(repoPath),
            () => this.generations[repoPath] === repositoryGeneration && state.discoveryState === 'available'),
        ])
        if (this.generations[repoPath] !== repositoryGeneration || state.discoveryState !== 'available') return
        if (incomplete === null || recoverable === null) return
        if (incomplete.status === 'error') {
          publishStackFailure(repoPath, 'recovery', STACK_COPY.operationHistory, incomplete.error)
          return
        }
        if (recoverable.status === 'error') {
          publishStackFailure(repoPath, 'recovery', STACK_COPY.operationHistory, recoverable.error)
          return
        }
        if (!isStackOperationList(incomplete.data) || !isStackOperationList(recoverable.data)) {
          publishStackFailure(repoPath, 'recovery', STACK_COPY.operationHistory, malformedPayloadError())
          return
        }
        this.rememberOperations(repoPath, [...incomplete.data, ...recoverable.data])
        state.incompleteOperations = incomplete.data
        const incompleteIds = new Set(incomplete.data.map((operation) => operation.id))
        state.recoverableOperations = recoverable.data.filter((operation) => !incompleteIds.has(operation.id))
        resolveStackFailure(repoPath, 'recovery')
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== repositoryGeneration || state.discoveryState !== 'available') return
        publishStackFailure(repoPath, 'recovery', STACK_COPY.operationHistory, toIpcError(reason, STACK_COPY.ipcFailed))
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
      if (state.discoveryState !== 'available') return false
      const repositoryGeneration = this.generations[repoPath]
      const failureSubject = `upstream-merge:${JSON.stringify([stackId, probe.edge.childBranch, probe.parentTipOid, probe.forkOid,
        probe.upstreamTipOid, providerHint])}`
      try {
        const result = await retryStackRequest(() => commands.detectStackMerge(repoPath, probe.parentTipOid,
          probe.forkOid, probe.upstreamTipOid, providerHint),
        () => this.generations[repoPath] === repositoryGeneration && state.discoveryState === 'available')
        if (this.generations[repoPath] !== repositoryGeneration || state.discoveryState !== 'available') return false
        if (result === null) return false
        if (result.status === 'error') {
          state.upstreamMergeError = result.error
          publishStackFailure(repoPath, failureSubject, STACK_COPY.upstreamMergeBannerHeading, result.error,
            { label: BACKGROUND_TASK_COPY.retry, run: async () => { await this.checkUpstreamMerge(repoPath, stackId, probe, providerHint) } })
          return false
        }
        if (!isStackMergeDetection(result.data)) {
          state.upstreamMergeError = malformedPayloadError()
          publishStackFailure(repoPath, failureSubject, STACK_COPY.upstreamMergeBannerHeading, state.upstreamMergeError,
            { label: BACKGROUND_TASK_COPY.retry, run: async () => { await this.checkUpstreamMerge(repoPath, stackId, probe, providerHint) } })
          return false
        }
        resolveStackFailure(repoPath, failureSubject)
        if (result.data.kind === 'notMerged') return true
        if (state.upstreamMergeBanner === null) {
          state.upstreamMergeBanner = {
            stackId,
            edge: probe.edge,
            newBaseBranch: probe.upstreamBranch,
            parentTipOid: probe.parentTipOid,
            detection: result.data,
          }
        }
        return true
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== repositoryGeneration || state.discoveryState !== 'available') return false
        state.upstreamMergeError = toIpcError(reason, STACK_COPY.ipcFailed)
        publishStackFailure(repoPath, failureSubject, STACK_COPY.upstreamMergeBannerHeading, state.upstreamMergeError,
          { label: BACKGROUND_TASK_COPY.retry, run: async () => { await this.checkUpstreamMerge(repoPath, stackId, probe, providerHint) } })
        return false
      }
    },
    // NGG-379: bounded, cached fan-out — only a resolved verdict is cached, and
    // truncation is reported through upstreamMergeScanIncomplete. An existing
    // banner never blocks the sweep (NGG-379 Minor 1): a new merge verdict
    // never overwrites it, so retrying a failed probe still runs.
    async checkUpstreamMerges(repoPath: string, branchTips: ReadonlyMap<string, string>): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const repositoryGeneration = this.generations[repoPath]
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
            useMessagesStore().add({ key: `stack-upstream-scan:${repoPath}`, severity: 'warning',
              failure: { kind: 'stack', repository: repoPath },
              source: STACK_COPY.upstreamMergeBannerHeading, text: STACK_COPY.upstreamMergeScanIncomplete })
            return
          }
          scanned += 1
          if (await this.checkUpstreamMerge(repoPath, stack.id, probe)) state.upstreamMergeChecked.add(digest)
          if (this.generations[repoPath] !== repositoryGeneration || state.discoveryState !== 'available') return
          if (state.upstreamMergeBanner !== bannerAtStart) return
        }
      }
      if (state.upstreamMergeScanIncomplete) useMessagesStore().add({ key: `stack-upstream-scan:${repoPath}`,
        failure: { kind: 'stack', repository: repoPath },
        severity: 'warning', source: STACK_COPY.upstreamMergeBannerHeading, text: STACK_COPY.upstreamMergeScanIncomplete })
      else useMessagesStore().dismissKey(`stack-upstream-scan:${repoPath}`)
    },
    // see NGG-453: one navigation view per join branch; gateOpen is read from
    // the engine reply and never recomputed here.
    async loadJoinNavigation(repoPath: string, stack: Stack): Promise<void> {
      const state = this.repoState(repoPath)
      if (state.discoveryState !== 'available') return
      const generation = (this.joinGenerations[repoPath] ?? 0) + 1
      this.joinGenerations[repoPath] = generation
      state.joinNavigation = {}
      try {
        for (const branchName of stackJoinBranchNames(stack)) {
          const result = await retryStackRequest(() => commands.getStackNavigationView(repoPath, stack, branchName),
            () => this.joinGenerations[repoPath] === generation)
          if (this.joinGenerations[repoPath] !== generation) return
          if (result === null) return
          if (result.status === 'error') {
            useMessagesStore().add({ key: `stack-join:${repoPath}:${branchName}`, severity: 'error',
              failure: { kind: 'stack', code: result.error.code, repository: repoPath },
              source: STACK_VIEW_COPY.stacks, text: STACK_COPY.joinNavigationFailed, detail: result.error.message })
            return
          }
          if (!isStackNavigationView(result.data)) {
            const error = malformedPayloadError()
            useMessagesStore().add({ key: `stack-join:${repoPath}:${branchName}`, severity: 'error',
              failure: { kind: 'stack', code: error.code, repository: repoPath },
              source: STACK_VIEW_COPY.stacks, text: STACK_COPY.joinNavigationFailed, detail: error.message })
            return
          }
          state.joinNavigation[branchName] = result.data
          useMessagesStore().dismissKey(`stack-join:${repoPath}:${branchName}`)
        }
        useMessagesStore().dismissKey(`stack-join:${repoPath}`)
      } catch (reason: unknown) {
        if (this.joinGenerations[repoPath] !== generation) return
        const error = toIpcError(reason, STACK_COPY.ipcFailed)
        useMessagesStore().add({ key: `stack-join:${repoPath}`, severity: 'error',
          failure: { kind: 'stack', code: error.code, repository: repoPath },
          source: STACK_VIEW_COPY.stacks, text: STACK_COPY.joinNavigationFailed, detail: error.message })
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
    // see NGG-458, NGG-459: the engine verifies and persists in one command.
    async reparentOntoMergedUpstream(repoPath: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      const banner = state.upstreamMergeBanner
      if (state.upstreamMergeReparentBusy || !upstreamMergeReparentOffered(banner) || banner === null) return false
      const stack = state.stacks.find((candidate) => candidate.id === banner.stackId) ?? null
      if (stack === null) return false
      if (stack.edges.filter((edge) => sameStackEdge(edge, banner.edge)).length !== 1) {
        publishUpstreamMergeReparentFailure(repoPath, stack.id, malformedPayloadError())
        return false
      }
      state.upstreamMergeReparentBusy = true
      state.upstreamMergeReparentedEdge = null
      try {
        const result = await retryStackRequest(() => commands.reparentStackOntoMergedUpstream(
          repoPath, stack.id, banner.edge, banner.newBaseBranch, banner.parentTipOid, banner.detection,
        ), () => state.upstreamMergeReparentBusy && state.upstreamMergeBanner === banner, 'none')
        if (result === null) return false
        if (result.status === 'error') {
          publishUpstreamMergeReparentFailure(repoPath, stack.id, result.error)
          return false
        }
        if (!isStack(result.data) || result.data.id !== stack.id
          || result.data.repositoryIdentity !== stack.repositoryIdentity) {
          publishUpstreamMergeReparentFailure(repoPath, stack.id, malformedPayloadError())
          return false
        }
        const reparentedEdges = result.data.edges.filter((edge) => edge.childBranch === banner.edge.childBranch
          && edge.parentBranch === banner.newBaseBranch && edge.primary === banner.edge.primary)
        if (reparentedEdges.length !== 1) {
          publishUpstreamMergeReparentFailure(repoPath, stack.id, malformedPayloadError())
          return false
        }
        const reparented = reparentedEdges[0]
        state.stacks = state.stacks.map((candidate) => candidate.id === result.data.id ? result.data : candidate)
        state.upstreamMergeBanner = null
        state.upstreamMergeReparentedEdge = reparented
        await this.afterMutation(repoPath)
        useMessagesStore().dismissKey(`stack-reparent:${JSON.stringify([repoPath, stack.id, 'upstream-merge-reparent'])}`)
        return true
      } catch (reason: unknown) {
        publishUpstreamMergeReparentFailure(repoPath, stack.id, toIpcError(reason, STACK_COPY.ipcFailed))
        return false
      } finally {
        state.upstreamMergeReparentBusy = false
      }
    },
    async detectImportable(repoPath: string, source: StackForeignStackSource = ipcForeignStackSource): Promise<void> {
      const state = this.repoState(repoPath)
      const messages = useMessagesStore()
      const generation = (this.importDetectionGenerations[repoPath] ?? 0) + 1
      this.importDetectionGenerations[repoPath] = generation
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.begin({ kind: 'component-progress', repoPath, subject: STACK_COPY.importDetectionProgress,
        identityKey: String(this.importDetectionGenerations[repoPath]) })
      state.importDetectionBusy = true
      try {
        const detections = await source.detect(repoPath,
          () => this.importDetectionGenerations[repoPath] === generation)
        if (this.importDetectionGenerations[repoPath] !== generation) return
        const failedDetection = detections.find(detection => detection.kind === 'failed')
        const detectionError = failedDetection?.kind === 'failed' ? failedDetection.error : null
        state.importDetectionError = detectionError
        const successfulDetections = detections.filter((detection): detection is ForeignStackDetection => detection.kind !== 'failed')
        if (detectionError !== null) messages.add({
          key: `stack-import-detection:${repoPath}`,
          identity: { kind: STACK_MESSAGE_KIND.importing, subject: `${repoPath}:detection` },
          failure: { kind: STACK_MESSAGE_KIND.importing, code: detectionError.code, repository: repoPath },
          severity: 'error', source: STACK_COPY.importPreviewHeading, text: detectionError.message,
          detail: detectionError.code,
          action: { label: BACKGROUND_TASK_COPY.retry, identity: `stack-import-detection:${repoPath}`,
            run: () => this.detectImportable(repoPath, source) },
        })
        else messages.dismissKey(`stack-import-detection:${repoPath}`)
        for (const detection of successfulDetections) {
          if (detection.kind === 'none') continue
          const key = `stack-import-unsupported:${repoPath}:${detection.tool}`
          if (detection.kind === 'importable' || detection.kind === 'nothingImportable') {
            messages.dismissKey(key)
            continue
          }
          if (detection.kind !== 'unsupportedVersion') continue
          messages.add({
            key,
            identity: { kind: STACK_MESSAGE_KIND.importing, subject: `${repoPath}:${detection.tool}:unsupported` },
            failure: { kind: STACK_MESSAGE_KIND.importing, repository: repoPath },
            severity: 'error', source: STACK_COPY.importPreviewHeading,
            text: STACK_COPY.importUnsupportedVersion(FOREIGN_STACK_TOOL_LABELS[detection.tool]),
            detail: detection.detail,
          })
        }
        for (const detection of successfulDetections) {
          if (detection.kind === 'none') continue
          const prefix = `stack-import:${repoPath}:${detection.tool}:`
          const unimportable = detection.kind === 'importable' ? detection.preview.unimportable : []
          const currentKeys = new Set(unimportable.map(item => `${prefix}${item.branchName}:${item.parentBranch ?? ''}`))
          for (const item of messages.items.filter(message => message.key.startsWith(prefix))) {
            if (!currentKeys.has(item.key)) messages.dismissKey(item.key)
          }
          for (const item of unimportable) messages.add({
            key: `${prefix}${item.branchName}:${item.parentBranch ?? ''}`,
            identity: { kind: STACK_MESSAGE_KIND.importing, subject: `${repoPath}:${detection.tool}:${item.branchName}:${item.parentBranch ?? ''}` },
            failure: { kind: STACK_MESSAGE_KIND.importing, repository: repoPath },
            severity: 'warning', source: STACK_COPY.importPreviewHeading,
            text: STACK_UNIMPORTABLE_REASON_LABELS[item.reason], detail: item.branchName,
          })
        }
        state.pendingImports = successfulDetections.filter((detection) => {
          if (detection.kind === 'none' || detection.kind === 'unsupportedVersion') return false
          const snapshot = detection.kind === 'importable' ? detection.preview.snapshot
            : detection.kind === 'nothingImportable' ? detection.snapshot : null
          if (snapshot !== null && state.stacks.some((stack) =>
            stack.provenance.kind === 'imported' &&
            stack.provenance.record.snapshot.tool === snapshot.tool &&
            stack.provenance.record.snapshot.location === snapshot.location &&
            stack.provenance.record.snapshot.digest === snapshot.digest,
          )) return false
          return !(detection.tool in state.dismissedImports) ||
            state.dismissedImports[detection.tool] !== foreignDetectionDigest(detection)
        })
        state.pendingImports.sort((left, right) => Number(right.kind === 'importable') - Number(left.kind === 'importable'))
        this.advanceImportOffer(repoPath)
      } catch (reason: unknown) {
        if (this.importDetectionGenerations[repoPath] !== generation) return
        state.pendingImports = []
        this.advanceImportOffer(repoPath)
        state.importDetectionError = toIpcError(reason, STACK_COPY.ipcFailed)
        messages.add({ key: `stack-import-detection:${repoPath}`,
          identity: { kind: STACK_MESSAGE_KIND.importing, subject: `${repoPath}:detection` },
          failure: { kind: STACK_MESSAGE_KIND.importing, code: state.importDetectionError.code, repository: repoPath },
          severity: 'error', source: STACK_COPY.importPreviewHeading, text: state.importDetectionError.message,
          detail: state.importDetectionError.code,
          action: { label: BACKGROUND_TASK_COPY.retry, identity: `stack-import-detection:${repoPath}`,
            run: () => this.detectImportable(repoPath, source) } })
      } finally {
        if (this.importDetectionGenerations[repoPath] === generation) {
          state.importDetectionBusy = false
          tasks.settle(taskId)
        } else tasks.abandon(taskId)
      }
    },
    advanceImportOffer(repoPath: string): void {
      const state = this.repoState(repoPath)
      state.importDetection = state.pendingImports.shift() ?? { kind: 'none' }
      state.importReoffered = state.importDetection.kind !== 'none' &&
        state.importDetection.tool in state.dismissedImports
    },
    dismissImportOffer(repoPath: string): void {
      const state = this.repoState(repoPath)
      const detection = state.importDetection
      if (detection.kind !== 'none') state.dismissedImports[detection.tool] = foreignDetectionDigest(detection)
      this.advanceImportOffer(repoPath)
    },
    // NGG-379/NGG-411: import confirm is the single mutating gesture — one
    // confirmStackImport carrying the per-branch membership selection, applied
    // as one transaction by the backend.
    async confirmImport(
      repoPath: string,
      preview: StackImportPreview,
      tool: ForeignStackTool,
      choices: readonly StackMembershipChoice[],
    ): Promise<boolean> {
      const state = this.repoState(repoPath)
      const importIdentity = { kind: STACK_MESSAGE_KIND.importing, subject: JSON.stringify([repoPath, tool]) }
      if (state.importBusy) return false
      if (!isStackImportPreview(preview)) {
        publishStackFailure(repoPath, 'import', STACK_COPY.importPreviewHeading, malformedPayloadError(), undefined, importIdentity)
        return false
      }
      state.importBusy = true
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.begin({ kind: 'component-progress', repoPath, subject: STACK_COPY.importConfirmationProgress })
      try {
        const result = await retryStackRequest(() => commands.confirmStackImport(repoPath, tool, preview, [...choices]),
          () => state.importBusy, 'none')
        if (result === null) return false
        if (result.status === 'error') {
          publishStackFailure(repoPath, 'import', STACK_COPY.importPreviewHeading, result.error, undefined, importIdentity)
          await this.load(repoPath)
          return false
        }
        state.showHandoffNotice = true
        state.handoffTool = tool
        resolveStackFailure(repoPath, 'import')
        const verificationPrefix = `stack-import-verification:${repoPath}:`
        const verificationKeys = new Set(result.data.verificationIssues.map(issue =>
          `${verificationPrefix}${issue.hint.branchName}:${issue.hint.changeRequestNumber}`))
        for (const item of useMessagesStore().items.filter(message => message.key.startsWith(verificationPrefix))) {
          if (!verificationKeys.has(item.key)) useMessagesStore().dismissKey(item.key)
        }
        for (const issue of result.data.verificationIssues) useMessagesStore().add({
          key: `stack-import-verification:${repoPath}:${issue.hint.branchName}:${issue.hint.changeRequestNumber}`,
          identity: { kind: STACK_MESSAGE_KIND.importing, subject: `${repoPath}:verification:${issue.hint.branchName}:${issue.hint.changeRequestNumber}` },
          failure: { kind: STACK_MESSAGE_KIND.importing, repository: repoPath },
          severity: 'warning', source: STACK_COPY.importPreviewHeading,
          text: STACK_IMPORT_VERIFICATION_REASON_LABELS[issue.reason], detail: issue.hint.branchName,
        })
        state.pendingImports = []
        this.advanceImportOffer(repoPath)
        await this.load(repoPath)
        await this.afterMutation(repoPath)
        await this.detectImportable(repoPath)
        return true
      } catch (reason: unknown) {
        publishStackFailure(repoPath, 'import', STACK_COPY.importPreviewHeading, toIpcError(reason, STACK_COPY.ipcFailed), undefined, importIdentity)
        return false
      } finally {
        state.importBusy = false
        tasks.settle(taskId)
      }
    },
    dismissHandoffNotice(repoPath: string): void {
      this.repoState(repoPath).showHandoffNotice = false
    },
  },
})
