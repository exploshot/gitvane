import { acknowledgeWorker, launchWorker, resetWorkerFixture, subscribeWorker, workerProfiles, deliverWorkerFixture } from './worker-ipc-fixture'
import {
  DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES,
  DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS,
  DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
  defaultDependencyInsightSettings,
} from '@/constants/dependencyInsights'
import { QA_COMMAND_UNAVAILABLE } from '@/constants/qa'
import { DEFAULT_INTERFACE_SCALE_PERCENT, DEFAULT_UI_FONT_SIZE_PX } from '@/constants/settings'
import { REVIEW_ORDER_RULE_TABLE_VERSION, defaultReviewOrderRules } from '@/constants/reviewOrder'
import { REMOTE_CONNECT_FAILURE_SCHEMA_VERSION } from '@/constants/remoteConnect'
import { STACK_CONFLICT_AGENT_COPY } from '@/constants/stackConflictAgent'
import type {
  AdvisoryCorpusStatus,
  AdvisoryCorpusSyncOutcome,
  AdvisoryProvenance,
  AgentRun,
  AgentRunDetail,
  AgentArtifactChunk,
  AuthorArtifact,
  AgentRunPage,
  AgentRunReplay,
  AgentWorktreeLease,
  AgentWorktreeOwnershipSnapshot,
  AgentSettingsStatus,
  ModelProviderLoginStatus,
  SigningSettings,
  AppSettings,
  ApplicationIdentity,
  BranchRef,
  BranchIntegrationOutcome,
  BranchIntegrationPreview,
  BranchIntegrationSession,
  BusDelivery,
  BusMailbox,
  BusPage,
  BusReviewBridge,
  BusMessage,
  BusConversationPage,
  BusReceipt,
  BusSubscription,
  CheckoutOutcome,
  CloneCancelOutcome,
  CloneStartOutcome,
  CommitNode,
  CommitGraph,
  CommitOutcome,
  CommitRange,
  DependencyAnalysisScope,
  DependencyComparison,
  DependencyInsight,
  DependencyInsightReport,
  DeleteRemoteBranchOutcome,
  DiffFile,
  DiffFileStats,
  DiffFileSummary,
  DiffLine,
  Ecosystem,
  FeedbackKind,
  FeedbackReceipt,
  FetchOutcome,
  ForwardRepositoryLinkOutcome,
  GraphPage,
  GraphRefsPage,
  GraphLayoutRow,
  GitVaneTool,
  HistoryIndexStatus,
  HostPlatform,
  ProfileWriterState,
  IpcError,
  RemoteConnectFailure,
  InboxRanking,
  PrInboxAccountStatus,
  JobProgress,
  LinkedProviderRepository,
  LocalCheckRun,
  LocalAgentReviewListOutcome,
  LocalAgentReviewOutcome,
  LocalAgentSuggestionOutcome,
  LocalPullRequestCreateOutcome,
  LocalPullRequestId,
  LocalPullRequestListOutcome,
  LocalPullRequestOpenOutcome,
  LocalPullRequestRecord,
  LocalReviewThreadListOutcome,
  LocalReviewThreadMutationOutcome,
  MergeLocalPullRequestOutcome,
  MergeConflict,
  ModelProviderSnapshot,
  McpServerActivation,
  OperationConsequence,
  PatchApplyOutcome,
  ProviderAccountListing,
  ProviderAccountView,
  ProviderIssue,
  ProviderIssuePage,
  ProviderChangedFile,
  ProviderChangeRequest,
  ProviderCheck,
  ProviderOAuthAvailability,
  ProviderRepository,
  ProviderReviewComment,
  ProviderReviewDetail,
  ProviderReviewPage,
  ProviderReviewReceipt,
  ProviderSignInStatus,
  PullOutcome,
  PurgeManifest,
  PurgeReport,
  PushOutcome,
  ReadLocalPullRequestDiffOutcome,
  RebaseAvailability,
  RebaseExecution,
  RebasePlan,
  RebaseRecovery,
  RebaseRecoveryListing,
  RemoteConnectionCatalog,
  RemoteDeploymentConsentGrant,
  RemoteDeploymentConsentList,
  RemoteDeploymentConsentRequest,
  RemoteDirectoryListing,
  RemoteEntry,
  RemoteHostSpecs,
  RunToolGrant,
  RunToolGrantPreview,
  RepositoryGrantList,
  RepositoryStatus,
  RepositoryCommandOptions,
  RepositorySettings,
  RepositoryWatchSubscription,
  ResolveRemoteBranchReviewResolution,
  ResourceBundleStatus,
  ReverseRepositoryLinkResolution,
  ReviewAnalysis,
  ReviewAnalysisManifest,
  ReviewMarkSet,
  ReviewAnalysisScope,
  ReviewDensity,
  ReviewNodeId,
  ReviewTabRepositoryResolution,
  RunLocalChecksOutcome,
  SessionDescription,
  SshConfigHosts,
  StoreIdentity,
  Stack,
  StackListing,
  StackBackupRestore,
  StackBranchSummary,
  StackRestorePoint,
  StackCheckoutRefresh,
  StackEdge,
  StackForeignSnapshot,
  StackImportOutcome,
  StackImportPreview,
  StackMergeDetection,
  StackNavigationView,
  StackOperation,
  StackPreview,
  StackProviderProjection,
  StackReconciliation,
  StackSubmissionPreview,
  StackSubmissionReceipt,
  StashEntry,
  StashListing,
  SubmoduleEntry,
  SubmoduleInspection,
  SubmoduleListing,
  SubtreeEntry,
  SubtreeListing,
  TagCreateOutcome,
  ToolApprovalScope,
  ToolCallRecord,
  ToolingConfigurationStatus,
  TrackerConnection,
  TrackerConnectOutcome,
  RepositoryTrackerBinding,
  TrackerIssueListOutcome,
  TrackerIssueOutcome,
  WorkspaceReview,
  Worktree,
  WorktreePruneResult,
  WorktreeState,
  WorktreeStateRead,
  WorktreeViewRead,
  WorkingFileRead,
  WorkingFileSave,
} from '../src/types/generated/bindings'

const QA_MODE = 'qa'
const DEFAULT_PATH = '/qa/gitvane'
const AGENT_RUN_ID = '00000000000000000000000000000001'
const AGENT_RUN_TIMESTAMP_MS = 1788512400000
const AGENT_RUN: AgentRun = {
  runId: AGENT_RUN_ID,
  runGroupId: AGENT_RUN_ID,
  repositoryId: DEFAULT_PATH,
  displayName: null,
  provider: null,
  ticketRef: null,
  worktreeId: null,
  worktreePath: null,
  kind: 'localTask',
  state: 'queued',
  requiredIsolation: 'directProcess',
  actualIsolation: null,
  attempt: 0,
  revision: 0,
  disposition: 'none',
  failure: null,
  waitingResetAtMs: null,
  createdAtMs: AGENT_RUN_TIMESTAMP_MS,
  updatedAtMs: AGENT_RUN_TIMESTAMP_MS,
}
const AGENT_RUN_PAGE: AgentRunPage = { rows: [AGENT_RUN], nextCursor: null }
const AGENT_RUN_REPLAY: AgentRunReplay = { events: [], nextSequence: 0, gapAfterSequence: null }
const AGENT_RUN_DETAIL: AgentRunDetail = { run: AGENT_RUN, repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null, egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 }
const AGENT_WORKTREE_OWNERS: AgentWorktreeOwnershipSnapshot = { state: 'available', value: { rows: [] } }
const AGENT_GUEST_MANIFEST_SHA256 = '0'.repeat(64)
const AGENT_SESSION_DESCRIPTION: SessionDescription = {
  sessionId: AGENT_RUN_ID,
  runId: AGENT_RUN_ID,
  isolation: 'microVm',
  architecture: 'aarch64',
  state: 'ready',
  guestManifestSha256: AGENT_GUEST_MANIFEST_SHA256,
  scratchUsedBytes: 0,
}
const CANONICALIZE_PATH_REQUIRED = 'canonicalize_repository_path requires a string path'
const HEAD_SHA = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
const ROOT_SHA = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
const MAIN_BRANCH = 'main'
const STACK_ID = 'qa-stack'
const STACK_BRANCH = 'feature/qa-stack'
const STACK_REMOTE_NAME = 'origin'
const STACK_JOIN_PARENT_BRANCH = 'feature/qa-join-parent'
const STACK_JOIN_POSITION_INDEX = 1
const STACK_JOIN_POSITION_COUNT = 2
const STACK_OPERATION_ID = '00000000-0000-4000-8000-000000000001'
const STACK_SUBMISSION_OPERATION_ID = '00000000-0000-4000-8000-000000000002'
const STACK_TIMESTAMP_MS = 1788512400000
const REVIEW_ANALYSIS_ORDER_RULE_DIGEST_CHARACTER = 'd'
const PURGE_PLAN_FINGERPRINT_CHARACTER = 'e'
const SHA256_HEX_LENGTH = 64
const TOOLING_SERVER_ID = 'qa.agent.tools'
const TOOLING_EXECUTABLE = '/bin/server'
const TOOLING_DIGEST = 'a'.repeat(SHA256_HEX_LENGTH)
const TOOLING_GRANT_FENCE = 1
const TOOLING_GRANT_DURATION_MS = 60_000
const TOOLING_ROLE_TOOLS: GitVaneTool[] = ['repository_status', 'commit_diff', 'commit_proposal']
let toolingApprovalScope: ToolApprovalScope = 'global'
const DEFAULT_REPOSITORY_SETTINGS: RepositorySettings = {
  structuralMergeEnabled: true,
  osSandboxAgentsEnabled: false,
}
const repositorySettings = new Map<string, RepositorySettings>()
const DEFAULT_REPOSITORY_COMMAND_OPTIONS: RepositoryCommandOptions = {
  fetchRemote: null,
  fetchPrune: false,
  fetchTags: true,
  pullPolicy: 'fastForwardOnly',
  pushRemote: null,
}
const repositoryCommandOptions = new Map<string, RepositoryCommandOptions>()
let toolingActivation: McpServerActivation | null = null
const REVIEW_ANALYSIS_ORDER_RULE_DIGEST = REVIEW_ANALYSIS_ORDER_RULE_DIGEST_CHARACTER.repeat(
  SHA256_HEX_LENGTH,
)
const PURGE_PLAN_FINGERPRINT = PURGE_PLAN_FINGERPRINT_CHARACTER.repeat(SHA256_HEX_LENGTH)
const REVIEW_SCOPE: ReviewAnalysisScope = {
  providerKind: 'gitHub',
  providerAccountId: 'qa-review-account',
  providerRepositoryId: 'qa-review-repository',
  pullRequestId: 'qa-review-pull-request',
  baseOid: ROOT_SHA,
  headOid: HEAD_SHA,
}
const REVIEW_MARKS: ReviewMarkSet = { current: [], olderHead: [] }
const REVIEW_DENSITY: ReviewDensity = '1x'
const REVIEW_EXPANDED_NODES: ReviewNodeId[] = []
const INBOX_ACCOUNTS: PrInboxAccountStatus[] = []
const LOCAL_PULL_REQUEST_ID: LocalPullRequestId = 'qa-local-pull-request'
const LOCAL_PULL_REQUEST_RECORD: LocalPullRequestRecord = {
  repository_identity: 'qa-local-repository',
  id: LOCAL_PULL_REQUEST_ID,
  title: 'QA local pull request',
  state: 'open',
  base_oid: ROOT_SHA,
  head_oid: HEAD_SHA,
  revision: 1,
  revision_oid: 'qa-local-pull-request-revision-1',
}
const WORKSPACE_REVIEW: WorkspaceReview = {
  connectionId: 'qa-github', remoteId: '', fullPath: DEFAULT_PATH, number: 1,
}
const REVIEW_ANALYSIS: ReviewAnalysis = {
  schemaVersion: 'pr-review-analysis/v5',
  scope: REVIEW_SCOPE,
  intent: 'Review the QA fixture',
  summary: 'A cached QA analysis is available.',
  confidence: null,
  stacks: [],
  files: [],
  fileTree: [],
  orderRuleVersion: REVIEW_ORDER_RULE_TABLE_VERSION,
  orderRuleDigest: REVIEW_ANALYSIS_ORDER_RULE_DIGEST,
  relations: [],
  relationsTruncated: false,
}
const REVIEW_ANALYSIS_MANIFEST: ReviewAnalysisManifest = {
  schemaVersion: REVIEW_ANALYSIS.schemaVersion,
  generation: 'qa-review-analysis-generation',
  scope: REVIEW_ANALYSIS.scope,
  intent: REVIEW_ANALYSIS.intent,
  summary: REVIEW_ANALYSIS.summary,
  confidence: REVIEW_ANALYSIS.confidence,
  orderRuleVersion: REVIEW_ANALYSIS.orderRuleVersion,
  orderRuleDigest: REVIEW_ANALYSIS.orderRuleDigest,
  relationsTruncated: REVIEW_ANALYSIS.relationsTruncated,
  stackIds: [],
  fileIds: [],
  fileTreeStackIds: [],
}
const REVIEW_INBOX_RANKING: InboxRanking = {
  policyVersion: 1,
  evaluatedAt: STACK_TIMESTAMP_MS,
  rows: [],
  accounts: [],
  truncated: false,
}

function reviewFileDiff(): DiffFile {
  return {
    context: {
      id: 'qa-review-file-context',
      target: { kind: 'treeToTree', oldSha: ROOT_SHA, newSha: HEAD_SHA },
      oldPathBytes: null,
      newPathBytes: [113, 97, 47, 114, 101, 118, 105, 101, 119, 46, 109, 100],
      oldLineCount: 0,
      newLineCount: 1,
    },
    contextUnavailableReason: null,
    oldPath: null,
    newPath: 'qa/review.md',
    status: 'added',
    binary: false,
    hunks: [{
      selection: null,
      header: '@@ -0,0 +1 @@',
      oldStart: 0,
      oldLines: 0,
      newStart: 1,
      newLines: 1,
      lines: [{
        origin: 'addition',
        oldLineno: null,
        newLineno: 1,
        content: 'QA review fixture\\n',
        rawContent: [81, 65, 32, 114, 101, 118, 105, 101, 119, 32, 102, 105, 120, 116, 117, 114, 101, 10],
      }],
    }],
  }
}

const STACK_EDGE: StackEdge = {
  childBranch: STACK_BRANCH, parentBranch: MAIN_BRANCH, forkOid: ROOT_SHA, primary: true,
}

function stackFixture(): Stack {
  return {
    id: STACK_ID, repositoryIdentity: `${DEFAULT_PATH}/.git`, trunkBranch: MAIN_BRANCH, displayName: null,
    schemaVersion: 2, provenance: { kind: 'native' },
    nodes: [{ branchName: STACK_BRANCH, tipOid: HEAD_SHA, providerBinding: null }],
    edges: [STACK_EDGE], nativeChainOverrides: [], frozenBranches: [],
  }
}

function stackSubmissionPreview(): StackSubmissionPreview {
  const layer = { branchName: STACK_BRANCH, tipOid: HEAD_SHA, providerBinding: null }
  return {
    repositoryIdentity: `${DEFAULT_PATH}/.git`, stackId: STACK_ID, stackSchemaVersion: 2,
    trunkBranch: MAIN_BRANCH, remoteName: STACK_REMOTE_NAME, layersBottomToTop: [layer],
    observedRemoteTips: [{ branchName: STACK_BRANCH, tip: { kind: 'absent' } }],
    providerSyncSteps: [], plannedActions: [{ kind: 'leasePush', layer, leaseFence: { kind: 'absent' } }],
    providerProjection: {
      stackId: STACK_ID, nativeChains: [], nativeChildByBranch: {}, baseChains: [], changeRequestBases: [],
      unprojectedEdges: [], rejectedOverrides: [],
    },
  }
}

function stackSubmissionReceipt(): StackSubmissionReceipt {
  return { operationId: STACK_SUBMISSION_OPERATION_ID, outcome: { kind: 'completed' } }
}

const IMPORTED_STACK_ID = 'imported-qa-stack'
const IMPORTED_BRANCH = 'feature/qa-imported'
const STACK_IMPORT_SNAPSHOT: StackForeignSnapshot = {
  tool: 'graphite', location: `${DEFAULT_PATH}/.git/.graphite_cache_persist`,
  detectedFormat: 'graphite-cache-persist', detectedVersion: '1', digest: 'qa-graphite-digest',
}

function importedStackFixture(): Stack {
  return {
    ...stackFixture(), id: IMPORTED_STACK_ID,
    provenance: {
      kind: 'imported',
      record: { snapshot: STACK_IMPORT_SNAPSHOT, importedAtUnixMs: STACK_TIMESTAMP_MS },
    },
    nodes: [{ branchName: IMPORTED_BRANCH, tipOid: HEAD_SHA, providerBinding: null }],
    edges: [{ childBranch: IMPORTED_BRANCH, parentBranch: MAIN_BRANCH, forkOid: ROOT_SHA, primary: true }],
    frozenBranches: [IMPORTED_BRANCH],
  }
}

function stackImportPreview(): StackImportPreview {
  return {
    snapshot: STACK_IMPORT_SNAPSHOT,
    stacks: [importedStackFixture()],
    unimportable: [{ branchName: 'wip/qa-unimportable', parentBranch: MAIN_BRANCH, reason: 'forkMissing' }],
    membershipChoices: [{
      branchName: STACK_BRANCH, existingStackId: STACK_ID,
      importedStackId: IMPORTED_STACK_ID, keep: 'imported',
    }],
    bindingHints: [{ branchName: IMPORTED_BRANCH, changeRequestNumber: 42 }],
    frozenBranches: [IMPORTED_BRANCH],
  }
}

function stackOperation(): StackOperation {
  return {
    id: STACK_OPERATION_ID, stackId: STACK_ID, kind: 'restack',
    state: { kind: 'completed' },
    steps: [{
      ordinal: 0, branchName: STACK_BRANCH, state: 'applied', resolution: 'syntheticAnchor',
      action: {
        kind: 'refUpdate', refName: `refs/heads/${STACK_BRANCH}`,
        expectedOid: ROOT_SHA, newOid: HEAD_SHA,
        backupRef: `refs/gitvane/stack-backup/${STACK_BRANCH}`,
      },
    }],
    mergeBaseCollapses: [{
      branchName: STACK_BRANCH,
      collapse: {
        forkOid: ROOT_SHA, graphMergeBaseOid: ROOT_SHA, recoveredAnchorOid: HEAD_SHA,
        anchorVerdict: 'recovered',
      },
    }],
    createdAtUnixMs: STACK_TIMESTAMP_MS, updatedAtUnixMs: STACK_TIMESTAMP_MS,
  }
}

function recoveredStackSubmission(): StackOperation {
  return {
    ...stackOperation(),
    id: STACK_SUBMISSION_OPERATION_ID,
    kind: 'submit',
    steps: [],
    mergeBaseCollapses: [],
  }
}
const TRACKER_CONNECTION: TrackerConnection = { connectionId: 'qa-youtrack', baseUrl: 'https://tracker.example.invalid/', label: 'QA tracker' }
const LINKED_PROVIDER_REPOSITORY: LinkedProviderRepository = {
  providerAccountId: 'qa-provider-account', host: 'github.com', fullPath: 'gitvane/gitvane',
}
const TRACKER_PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII='
const NO_FIXTURE = 'NGG-62: no fixture for command'
const FORCED_FAILURE = 'NGG-62: forced failure for command'
export const remoteConnectFailureFixture: RemoteConnectFailure = {
  schemaVersion: REMOTE_CONNECT_FAILURE_SCHEMA_VERSION,
  code: 'hostKeyChanged',
  phase: 'capability',
  exitCode: null,
  cleanupCode: 'timedOut',
  stagingPath: '/home/fixture/.gitvane-stage-abc',
  host: 'build-host',
  elapsedMs: 10_021,
  budgetMs: 30_000,
}
const CREDENTIAL_COMMANDS = new Set(['connect_provider', 'connect_issue_tracker', 'connect_jira_issue_tracker'])
const signature = {
  name: 'QA Author',
  email: 'qa@example.invalid',
  timestamp: 1788512400,
  offsetMinutes: 0,
}
const commits: CommitNode[] = [
  { sha: HEAD_SHA, parents: [ROOT_SHA], author: signature, committer: signature,
    summary: 'Add browser QA harness', body: null },
  { sha: ROOT_SHA, parents: [], author: signature, committer: signature,
    summary: 'Initialize repository', body: null },
]
const graphLayout: GraphLayoutRow[] = commits.map((node, row) => ({
  sha: node.sha, row, lane: 0,
  edges: node.parents.map(parentSha => ({ parentSha, parentLane: 0, parentRow: commits.findIndex(parent => parent.sha === parentSha) })),
}))
const branches: BranchRef[] = [
  { name: MAIN_BRANCH, fullName: 'refs/heads/main', kind: 'localBranch',
    remoteName: null, targetSha: HEAD_SHA, isHead: true, upstream: 'origin/main', ahead: 1, behind: 0 },
  { name: 'origin/main', fullName: 'refs/remotes/origin/main', kind: 'remoteBranch',
    remoteName: 'origin', targetSha: ROOT_SHA, isHead: false, upstream: null, ahead: 0, behind: 0 },
]
const status: RepositoryStatus = {
  head: MAIN_BRANCH,
  headSha: HEAD_SHA,
  detached: false,
  entries: [{ path: 'qa/README.md', origPath: null,
    indexStatus: 'unmodified', worktreeStatus: 'modified' }],
}

function emptyPage<T>(): { items: T[]; nextCursor: string | null } {
  return { items: [], nextCursor: null }
}
function commitOutcome(): CommitOutcome {
  return { commitOid: HEAD_SHA }
}
function rebaseExecution(): RebaseExecution {
  return { sequencerHeadOid: HEAD_SHA, appliedStepCount: 0, pause: null }
}
function rebasePlan(): RebasePlan {
  return { upstreamOid: ROOT_SHA, headOid: HEAD_SHA, steps: [] }
}
function worktreeState(): WorktreeState {
  return {
    worktree: { path: DEFAULT_PATH, branchName: MAIN_BRANCH, headOid: HEAD_SHA, locked: false, lockReason: null, prunable: false },
    cleanupRecovery: [], isCurrent: true,
    status,
  }
}
function pushOutcome(): PushOutcome {
  return { remoteName: '', branchName: MAIN_BRANCH, localOid: HEAD_SHA, advertisedRemoteOid: null, remoteOid: HEAD_SHA, warnings: [] }
}
function purgeReport(): PurgeReport {
  return {
    purgeId: '', planFingerprint: PURGE_PLAN_FINGERPRINT, commitsScanned: 0, commitsRewritten: 0, commitsDropped: 0, blobsRemoved: 0,
    blobsRedacted: 0, refsUpdated: [], signaturesDropped: 0, remotesContaining: [],
  }
}
function undonePurgeReport(): PurgeReport {
  return { ...purgeReport(), planFingerprint: null }
}
function providerSignInStatus(): ProviderSignInStatus {
  return {
    attemptId: '', kind: 'gitHub', state: 'idle', verificationUrl: null, userCode: null,
    expiresInSeconds: null, pollIntervalSeconds: null, account: null, failure: null,
  }
}
function providerChangeRequest(): ProviderChangeRequest {
  return {
    id: '', number: 0, title: '', body: '', state: 'open', draft: false, author: '',
    sourceBranch: '', targetBranch: '', headOid: HEAD_SHA, baseOid: null, fromFork: false,
    webUrl: '', updatedAt: '', changedFiles: null,
  }
}
const DEPENDENCY_SCOPE_INVALID = 'Invalid QA dependency scope'
const DEPENDENCY_SELECTION_ID = 'qa-dependency-selection'
const DEPENDENCY_SELECTION_GENERATION = 1
const DEPENDENCY_INSIGHTS_PROVENANCE: AdvisoryProvenance = {
  source: 'osvBulkExport', bundleRevisionSha256: null, fetchedAtMillis: null, freshness: 'absent',
}
const QA_CORPUS_RECORDS_PER_ECOSYSTEM = 1
const QA_CORPUS_DIGEST_HEX_LENGTH = 64
const QA_CORPUS_REVISION = 'a'.repeat(QA_CORPUS_DIGEST_HEX_LENGTH)
const QA_CORPUS_REQUEST_INVALID = 'Invalid QA advisory corpus request'
function dependencyInsight(): DependencyInsight {
  return {
    identity: {
      ecosystem: 'npm', name: 'left-pad', aliasOf: null, source: 'registry',
      manifestPath: 'package.json', workspaceRoot: '',
    },
    declared: { raw: '^1.3.0', span: null, kind: 'caret' },
    resolved: { version: '1.3.0', span: null, lockfilePath: 'pnpm-lock.yaml' },
    resolutionState: 'resolved',
    findings: [],
    releases: {
      latestWithinConstraint: null, latestStableOverall: null, majorUpgrade: false, state: 'unknown',
    },
    provenance: DEPENDENCY_INSIGHTS_PROVENANCE,
    status: 'offline',
    unsupportedReason: null, failureReason: null,
  }
}
function dependencyAnalysisScope(args?: InvokeArgs): DependencyAnalysisScope {
  if (args === undefined) return {
    selectionId: DEPENDENCY_SELECTION_ID, generation: DEPENDENCY_SELECTION_GENERATION,
    headRevision: HEAD_SHA, baseRevision: null,
    ecosystems: [...DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS],
  }
  const scope = args.scope
  if (typeof scope !== 'object' || scope === null
    || !('selectionId' in scope) || typeof scope.selectionId !== 'string'
    || !('generation' in scope) || typeof scope.generation !== 'number'
    || !('headRevision' in scope) || typeof scope.headRevision !== 'string'
    || !('baseRevision' in scope) || !(scope.baseRevision === null || typeof scope.baseRevision === 'string')
    || !('ecosystems' in scope) || !Array.isArray(scope.ecosystems)) {
    throw { code: 'validation', message: DEPENDENCY_SCOPE_INVALID } satisfies IpcError
  }
  const ecosystems = scope.ecosystems.filter((value: unknown): value is Ecosystem => value === 'npm' || value === 'cratesIo')
  if (ecosystems.length !== scope.ecosystems.length) {
    throw { code: 'validation', message: DEPENDENCY_SCOPE_INVALID } satisfies IpcError
  }
  return { selectionId: scope.selectionId, generation: scope.generation, headRevision: scope.headRevision,
    baseRevision: scope.baseRevision, ecosystems }
}
export function dependencyInsightReport(args?: InvokeArgs): DependencyInsightReport {
  const scope = dependencyAnalysisScope(args)
  const insights = scope.ecosystems.includes('npm') ? [dependencyInsight()] : []
  return {
    schemaVersion: DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
    scope,
    insights,
    provenance: insights.map(row => ({ ecosystem: row.identity.ecosystem, provenance: row.provenance })),
    truncated: false,
  }
}
function advisoryCorpusStatus(): AdvisoryCorpusStatus {
  return {
    provenance: DEPENDENCY_INSIGHTS_PROVENANCE,
    recordCount: 0,
    occupiedBytes: 0,
    budgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES,
    countsByEcosystem: DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS.map(ecosystem => ({ ecosystem, count: 0 })),
  }
}
function submoduleEntry(): SubmoduleEntry {
  return {
    path: '', metadata: { kind: 'undeclared' }, headPin: { kind: 'unborn' },
    indexPin: { kind: 'absent' }, presence: { kind: 'missing' },
  }
}
function subtreeEntry(): SubtreeEntry {
  return {
    prefix: '', splitCommit: null, mainlineCommit: null, remoteHint: null, lastSyncCommit: ROOT_SHA,
  }
}

type InvokeArgs = Record<string, unknown> | undefined
const UPDATE_STACK_REQUIRES_STACK = 'update_stack requires a stack'
type Callback = (value: unknown) => void
const log: { command: string; args: InvokeArgs }[] = []
const failures = new Map<string, IpcError>()
const callbacks = new Map<number, Callback>()
let callbackId = 0
let stashSequence = 0
let jobSequence = 0
const MAX_JOB_SEQUENCE = 2 ** 32 - 1
const stashes = new Map<string, StashEntry[]>()

function invalidStashRequest(message: string): never {
  throw { code: 'validation', message } satisfies IpcError
}

function stashRepository(args: InvokeArgs): string {
  if (typeof args?.repoPath !== 'string' || args.repoPath.length === 0) {
    return invalidStashRequest('QA stash command requires a repository path')
  }
  return args.repoPath
}

function stashRequest(args: InvokeArgs): Record<string, unknown> {
  const request = args?.request
  if (typeof request !== 'object' || request === null || Array.isArray(request)) {
    return invalidStashRequest('QA stash command requires a request')
  }
  return request as Record<string, unknown>
}

function stashListing(repoPath: string): StashListing {
  return { entries: (stashes.get(repoPath) ?? []).map((entry, index) => ({ ...entry, index })) }
}

function saveStashFixture(args: InvokeArgs): StashEntry {
  const repoPath = stashRepository(args)
  const request = stashRequest(args)
  if ((request.message !== null && typeof request.message !== 'string') ||
      typeof request.includeUntracked !== 'boolean' || typeof request.keepIndex !== 'boolean') {
    return invalidStashRequest('QA stash save requires message, includeUntracked and keepIndex')
  }
  const oid = (++stashSequence).toString(16).padStart(40, '0')
  const entry: StashEntry = {
    index: 0, oid, message: request.message ?? `WIP on ${MAIN_BRANCH}`,
    parentOid: HEAD_SHA, untrackedParentOid: null,
    branchName: MAIN_BRANCH, createdAt: signature.timestamp,
  }
  stashes.set(repoPath, [entry, ...stashListing(repoPath).entries])
  return entry
}

function mutateStashFixture(args: InvokeArgs, operation: 'apply' | 'pop' | 'drop'): StashListing {
  const repoPath = stashRepository(args)
  const request = stashRequest(args)
  if (typeof request.index !== 'number' || !Number.isSafeInteger(request.index) ||
      request.index < 0 || typeof request.oid !== 'string' ||
      (operation !== 'drop' && typeof request.reinstateIndex !== 'boolean')) {
    return invalidStashRequest('QA stash mutation requires a valid index and OID')
  }
  const entries = stashListing(repoPath).entries
  if (entries[request.index]?.oid !== request.oid) {
    return invalidStashRequest('The stash list changed. Select the stash again.')
  }
  if (operation !== 'apply') {
    entries.splice(request.index, 1)
    stashes.set(repoPath, entries)
  }
  return stashListing(repoPath)
}

export const control = {
  log,
  workerOutput: deliverWorkerFixture,
  dialogPath: DEFAULT_PATH as string | null,
  fail(command: string) {
    failures.set(command, { code: 'ipc', message: `${FORCED_FAILURE}: ${command}` })
  },
  failRemoteConnect(failure: RemoteConnectFailure = remoteConnectFailureFixture) {
    failures.set('connect', {
      code: 'remote_connect',
      message: 'Remote connection failed',
      remoteConnect: failure,
    })
  },
  reset() {
    log.length = 0
    failures.clear()
    resetWorkerFixture()
    stashes.clear()
    stashSequence = 0
    jobSequence = 0
    toolingApprovalScope = 'global'
    repositorySettings.clear()
    repositoryCommandOptions.clear()
    toolingActivation = null
    control.dialogPath = DEFAULT_PATH
  },
}

export function noFixtureMessage(command: string): string {
  return `${NO_FIXTURE}: ${command}`
}

const BUS_INITIAL_SEQUENCE = 0
const BUS_MESSAGE_SEQUENCE = 1
const BUS_SUBSCRIPTION_ID = 1
const BUS_INITIAL_ATTEMPTS = 0
const BUS_INITIAL_CLAIM_GENERATION = 0
const BUS_MESSAGE: BusMessage = {
  seq: BUS_MESSAGE_SEQUENCE,
  id: 'qa-bus-message',
  threadId: 'qa-bus-thread',
  sender: 'qa-bus-sender',
  provenance: 'human',
  kind: 'note',
  body: 'QA bus message',
  sentAtMs: STACK_TIMESTAMP_MS,
}
const BUS_DELIVERY: BusDelivery = {
  id: 'qa-bus-delivery', message: BUS_MESSAGE, recipient: 'qa-bus-recipient',
  state: 'pending', attempts: BUS_INITIAL_ATTEMPTS,
  claimGeneration: BUS_INITIAL_CLAIM_GENERATION, leasedUntilMs: null,
  refusalReason: null,
}

const MODEL_PROVIDER_SNAPSHOT: ModelProviderSnapshot = {
  revision: 'qa-model-provider-revision', accounts: [], availableCapacity: 0, coolingCapacity: 0,
  claudeAvailable: false, codexAvailable: false,
}

const MODEL_PROVIDER_LOGIN_UNAVAILABLE: ModelProviderLoginStatus = {
  accountId: null, phase: 'unavailable', code: null, terminalCommand: null, terminalFallback: false,
}

const AGENT_SETTINGS_STATUS: AgentSettingsStatus = {
  codexInstalled: false, claudeCodeInstalled: false, effectiveBackend: null, fallbackReason: null,
  mcpEndpointEnabled: false, mcpEndpointAddress: null,
}

const SIGNING_SETTINGS: SigningSettings = {
  global: { format: 'openpgp', key: null, commitSign: false, tagSign: false, gpgProgram: null, sshProgram: null },
  effective: null,
}

function unavailableConflictAgent(): never {
  throw { code: 'ipc', message: STACK_CONFLICT_AGENT_COPY.unavailable } satisfies IpcError
}

function unavailableQaCommand(): never {
  throw { code: 'ipc', message: QA_COMMAND_UNAVAILABLE } satisfies IpcError
}

export const fixtures: Record<string, (args?: InvokeArgs) => unknown> = {
  get_host_platform: (): HostPlatform => 'linux',
  get_profile_writer_state: (): ProfileWriterState => ({ kind: 'alone' }),
  get_guest_layer_status: unavailableQaCommand,
  fetch_guest_layer: unavailableQaCommand,
  remove_guest_layer: unavailableQaCommand,
  prune_guest_layers: unavailableQaCommand,
  list_flows: unavailableQaCommand,
  list_flow_executions: (): unknown[] => [],
  get_flow_execution: unavailableQaCommand,
  get_flow_execution_for_run: (): null => null,
  start_flow_execution: unavailableQaCommand,
  approve_flow_execution: unavailableQaCommand,
  reject_flow_execution: unavailableQaCommand,
  stop_flow_execution: unavailableQaCommand,
  get_flow: unavailableQaCommand,
  create_flow: unavailableQaCommand,
  duplicate_flow: unavailableQaCommand,
  archive_flow: unavailableQaCommand,
  restore_flow: unavailableQaCommand,
  save_flow_draft: unavailableQaCommand,
  save_flow_version: unavailableQaCommand,
  import_flow_yaml: unavailableQaCommand,
  export_flow_yaml: unavailableQaCommand,
  validate_flow: unavailableQaCommand,
  parse_flow_yaml: unavailableQaCommand,
  render_flow_yaml: unavailableQaCommand,
  simulate_flow: unavailableQaCommand,
  multiplan_list: unavailableQaCommand,
  multiplan_show: unavailableQaCommand,
  multiplan_list_for_repository: unavailableQaCommand,
  multiplan_create: unavailableQaCommand,
  multiplan_next: unavailableQaCommand,
  multiplan_mark_read: unavailableQaCommand,
  multiplan_window_get: unavailableQaCommand,
  multiplan_window_set: unavailableQaCommand,
  multiplan_create_from_stack: unavailableQaCommand,
  multiplan_nearby: unavailableQaCommand,
  multiplan_add_provider: unavailableQaCommand,
  multiplan_approve: unavailableQaCommand,
  multiplan_queued_builds: unavailableQaCommand,
  multiplan_approval_states: unavailableQaCommand,
  multiplan_start_ready_build: unavailableQaCommand,
  multiplan_list_questions: unavailableQaCommand,
  multiplan_ask: unavailableQaCommand,
  multiplan_answer: unavailableQaCommand,
  multiplan_reopen: unavailableQaCommand,
  multiplan_resolve_suggestion: unavailableQaCommand,
  multiplan_set_agent_questions_enabled: unavailableQaCommand,
  create_stack: unavailableQaCommand,
  get_gui_bus_principal: (): string => BUS_DELIVERY.recipient,
  get_bus_mailbox_mode: (): string => 'accept',
  get_agent_bus_mailboxes: (): BusMailbox[] => [],
  set_agent_bus_mailbox_mode: (): null => null,
  list_agent_bus_held_deliveries: (): BusPage => ({ rows: [], nextSeq: BUS_INITIAL_SEQUENCE, hasMore: false }),
  release_agent_bus_held_delivery: (): null => null,
  bridge_review_bus_comment: (args): BusReviewBridge => ({
    principalId: BUS_DELIVERY.recipient,
    threadId: BUS_MESSAGE.threadId,
    reviewRef: typeof args?.reviewRef === 'string' ? args.reviewRef : REVIEW_SCOPE.pullRequestId,
  }),
  send_bus_message: (): BusMessage => BUS_MESSAGE,
  list_bus_inbox: (): BusConversationPage => ({ rows: [], nextSeq: BUS_INITIAL_SEQUENCE, hasMore: false }),
  read_bus_message: (): BusDelivery => BUS_DELIVERY,
  acknowledge_bus_delivery: (): BusReceipt => ({ deliveryId: BUS_DELIVERY.id, state: 'acked', atMs: STACK_TIMESTAMP_MS }),
  set_bus_mailbox_mode: (): null => null,
  release_held_bus_delivery: (): null => null,
  subscribe_bus_changes: (): BusSubscription => ({ subscriptionId: BUS_SUBSCRIPTION_ID, initialSeq: BUS_INITIAL_SEQUENCE }),
  unsubscribe_bus_changes: (): null => null,
  get_model_provider_snapshot: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  get_model_pool_observability: unavailableQaCommand,
  get_pool_history_retention: unavailableQaCommand,
  set_pool_history_retention: unavailableQaCommand,
  add_model_provider_account: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  remove_model_provider_account: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  reorder_model_provider_accounts: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  set_model_provider_account_enabled: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  set_model_provider_account_concurrency: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  rename_model_provider_account: (): ModelProviderSnapshot => MODEL_PROVIDER_SNAPSHOT,
  begin_model_provider_login: (): ModelProviderLoginStatus => MODEL_PROVIDER_LOGIN_UNAVAILABLE,
  poll_model_provider_login: (): ModelProviderLoginStatus => MODEL_PROVIDER_LOGIN_UNAVAILABLE,
  cancel_model_provider_login: (): ModelProviderLoginStatus => MODEL_PROVIDER_LOGIN_UNAVAILABLE,
  get_agent_settings_status: (): AgentSettingsStatus => AGENT_SETTINGS_STATUS,
  set_local_task_launch_override: unavailableQaCommand,
  get_user_layer_status: unavailableQaCommand,
  build_user_layer: unavailableQaCommand,
  activate_user_layer: unavailableQaCommand,
  remove_user_layer: unavailableQaCommand,
  retry_credential_store: (): null => null,
  get_signing_settings: (): SigningSettings => SIGNING_SETTINGS,
  set_global_signing_value: (): null => null,
  start_agent_run: (): AgentRun => AGENT_RUN,
  conflict_agent_available: (): null => null,
  get_conflict_agent_bundle: unavailableConflictAgent,
  dispatch_conflict_agent: unavailableConflictAgent,
  get_conflict_agent_proposal: unavailableConflictAgent,
  get_conflict_agent_draft: (): null => null,
  discard_conflict_agent_proposal: unavailableConflictAgent,
  accept_conflict_agent_proposal: unavailableConflictAgent,
  get_agent_author_artifact: (): AuthorArtifact => ({ kind: 'Unavailable', data: { reason: 'WorktreeMissing' } }),
  publish_agent_author: unavailableQaCommand,
  get_local_agent_review_capability: (): boolean => false,
  start_local_agent_review: (): LocalAgentReviewOutcome => ({ kind: 'unavailable', data: 'repositoryUnavailable' }),
  list_local_agent_reviews: (): LocalAgentReviewListOutcome => ({ kind: 'unavailable', data: 'repositoryUnavailable' }),
  settle_local_agent_suggestion: (): LocalAgentSuggestionOutcome => ({ kind: 'unavailable', data: 'repositoryUnavailable' }),
  get_agent_run: (): AgentRun => AGENT_RUN,
  get_agent_environment_status: () => ({ configured: false, snapshotKey: null, cached: false, entries: 0, bytes: 0, budgetBytes: 0 }),
  get_agent_egress_host_approval: unavailableQaCommand,
  approve_agent_egress_hosts: unavailableQaCommand,
  rebuild_agent_environment: unavailableQaCommand,
  prune_agent_environments: (): number => 0,
  get_agent_run_stats: () => ({ state: 'repositoryUnavailable' }),
  get_agent_run_detail: (): AgentRunDetail => AGENT_RUN_DETAIL,
  read_agent_artifact_chunk: (args): AgentArtifactChunk => ({ artifactId: args?.artifactId as string, offset: args?.offset as number, bytes: [], eof: true }),
  list_agent_runs: (): AgentRunPage => AGENT_RUN_PAGE,
  get_agent_run_replay: (): AgentRunReplay => AGENT_RUN_REPLAY,
  list_agent_worktree_owners: (): AgentWorktreeOwnershipSnapshot => AGENT_WORKTREE_OWNERS,
  get_agent_session_description: (): SessionDescription => AGENT_SESSION_DESCRIPTION,
  cancel_agent_run: (): AgentRun => ({ ...AGENT_RUN, state: 'cancelled', revision: 1 }),
  pause_agent_run: (): AgentRun => ({ ...AGENT_RUN, state: 'paused', revision: 1 }),
  resume_agent_run: (): AgentRun => AGENT_RUN,
  subscribe_agent_runs: (): null => null,
  preview_run_tool_grant: (args): RunToolGrantPreview => ({
    runId: args?.runId as string,
    fence: TOOLING_GRANT_FENCE,
    roleTemplate: { role: 'author', tools: TOOLING_ROLE_TOOLS },
    policyDecisions: TOOLING_ROLE_TOOLS.map(tool => ({ tool, decision: 'allowed' })),
    server: TOOLING_SERVER_ID,
    configurationDigest: TOOLING_DIGEST,
  }),
  approve_run_tool_grant: (args): RunToolGrant => ({
    runId: args?.runId as string,
    fence: TOOLING_GRANT_FENCE,
    configurationDigest: TOOLING_DIGEST,
    approvedTools: args?.tools as GitVaneTool[],
    expiresAtMs: Date.now() + TOOLING_GRANT_DURATION_MS,
  }),
  list_run_tool_calls: (): ToolCallRecord[] => [],
  set_mcp_server_activation: (args): McpServerActivation => {
    toolingActivation = {
      repositoryIdentity: args?.repositoryPath as string,
      serverId: args?.serverId as string,
      definitionDigest: args?.definitionDigest as string,
      active: args?.active as boolean,
      updatedAtMs: Date.now(),
    }
    return toolingActivation
  },
  get_tooling_configuration_status: (): ToolingConfigurationStatus => ({
    servers: [{
      serverId: TOOLING_SERVER_ID,
      effectiveDigest: TOOLING_DIGEST,
      definition: { id: TOOLING_SERVER_ID, transport: 'guestStdio', executable: TOOLING_EXECUTABLE, workdir: null },
      activation: toolingActivation,
    }],
    approvalScope: toolingApprovalScope,
    approvedTools: null,
  }),
  get_tool_approval_scope: (): ToolApprovalScope => toolingApprovalScope,
  set_tool_approval_scope: (args): ToolApprovalScope => {
    toolingApprovalScope = args?.scope as ToolApprovalScope
    return toolingApprovalScope
  },
  load_recent_repositories: (): [] => [],
  replace_recent_repositories: (): null => null,
  list_dropped_entity_changes: () => [],
  mark_dropped_entity_change_reviewed: () => false,
  analyze_pull_request: (): ReviewAnalysisManifest => REVIEW_ANALYSIS_MANIFEST,
  get_review_analysis_manifest: (): ReviewAnalysisManifest => REVIEW_ANALYSIS_MANIFEST,
  get_review_precompute_progress: (): null => null,
  get_review_analysis_page: (): null => null,
  set_review_mark: (): ReviewMarkSet => REVIEW_MARKS,
  clear_review_mark: (): ReviewMarkSet => REVIEW_MARKS,
  list_review_marks: (): ReviewMarkSet => REVIEW_MARKS,
  get_review_density: (): ReviewDensity => REVIEW_DENSITY,
  set_review_density: (): ReviewDensity => REVIEW_DENSITY,
  get_review_node_expansions: (): ReviewNodeId[] => REVIEW_EXPANDED_NODES,
  set_review_node_expanded: (): ReviewNodeId[] => REVIEW_EXPANDED_NODES,
  set_review_nodes_expanded: (args) => {
    const request = args?.request as { nodeIds: ReviewNodeId[]; expanded: boolean } | undefined
    if (request === undefined) throw new Error('Missing review node expansion request')
    return request.nodeIds.map(nodeId => ({ nodeId, expanded: request.expanded }))
  },
  rank_pull_request_inbox: (): InboxRanking => REVIEW_INBOX_RANKING,
  get_review_file_diff: reviewFileDiff,
  get_review_image_diff: unavailableQaCommand,
  read_review_image_blob: unavailableQaCommand,
  create_local_pull_request: (): LocalPullRequestCreateOutcome => ({
    kind: 'Created',
    data: { record: LOCAL_PULL_REQUEST_RECORD, projection: { kind: 'Current' } },
  }),
  advance_local_pull_request: () => ({
    kind: 'Refused', data: { reason: { kind: 'Missing' } },
  }),
  merge_local_pull_request: (): MergeLocalPullRequestOutcome => ({
    kind: 'Refused',
    data: { reason: { kind: 'ThreadStateUnavailable' } },
  }),
  open_local_pull_request: (): LocalPullRequestOpenOutcome => ({
    kind: 'Found',
    data: { record: LOCAL_PULL_REQUEST_RECORD },
  }),
  list_local_pull_requests: (): LocalPullRequestListOutcome => ({
    kind: 'Listed',
    data: { records: [LOCAL_PULL_REQUEST_RECORD] },
  }),
  read_local_pull_request_diff: (): ReadLocalPullRequestDiffOutcome => ({
    kind: 'Found',
    data: { diff: { record: LOCAL_PULL_REQUEST_RECORD, files: [] } },
  }),
  reply_local_review_thread: (): LocalReviewThreadMutationOutcome => ({
    kind: 'refused', reason: { kind: 'pullRequestMissing' },
  }),
  resolve_local_review_thread: (): LocalReviewThreadMutationOutcome => ({
    kind: 'refused', reason: { kind: 'pullRequestMissing' },
  }),
  list_local_review_threads: (): LocalReviewThreadListOutcome => ({
    kind: 'listed', result: { revisionOid: LOCAL_PULL_REQUEST_RECORD.revision_oid, threads: [] },
  }),
  put_local_check_definition: unavailableQaCommand,
  list_local_check_definitions: unavailableQaCommand,
  remove_local_check_definition: unavailableQaCommand,
  run_local_checks: (): RunLocalChecksOutcome => ({
    kind: 'Refused', data: { reason: { kind: 'NotOpen' } },
  }),
  get_latest_local_check_run: (): LocalCheckRun | null => null,
  list_stacks_for_repository: (): StackListing => ({
    stacks: [stackFixture()], candidates: [], rejected: [], discoveryState: 'available',
  }),
  get_worktree_overlaps: () => ({ generation: '', overlaps: [], unavailable: [], truncated: [] }),
  stack_revision: (): number => 0,
  get_stack: stackFixture,
  reconcile_stack: (): StackReconciliation[] => [
    { branchName: STACK_BRANCH, outcome: { kind: 'inSync' } },
  ],
  read_stack_branch_summaries: (): StackBranchSummary[] => [{
    branchName: STACK_BRANCH, parentBranch: MAIN_BRANCH, parentTipOid: ROOT_SHA, baseOid: ROOT_SHA, tipOid: HEAD_SHA,
    ahead: 1, behind: 0, filesChanged: 1, additions: 3, deletions: 1,
    commits: [{ oid: HEAD_SHA, subject: 'Build the QA stack' }], commitsTruncated: false,
    checkedOut: false, canAdoptTip: false, pullRequest: null, unavailable: null,
  }],
  update_stack: (args?: InvokeArgs): Stack => {
    const stack = args?.stack
    if (typeof stack !== 'object' || stack === null) {
      throw { code: 'validation', message: UPDATE_STACK_REQUIRES_STACK } satisfies IpcError
    }
    return stack as Stack
  },
  adopt_stack_candidate: unavailableQaCommand,
  preview_stack_submission: stackSubmissionPreview,
  confirm_stack_submission: stackSubmissionReceipt,
  recover_uncertain_stack_submission: recoveredStackSubmission,
  preview_stack_import: (): StackImportPreview | null => stackImportPreview(),
  confirm_stack_import: (): StackImportOutcome => ({
    record: { snapshot: STACK_IMPORT_SNAPSHOT, importedAtUnixMs: STACK_TIMESTAMP_MS },
    importedStacks: [importedStackFixture()],
    rewrittenStacks: [stackFixture()],
    removedStackIds: [],
    verificationIssues: [],
  }),
  preview_stack_restack: (): StackPreview => ({
    stackId: STACK_ID, operationKind: 'restack', affectedRefs: [],
    nodes: [{ branchName: STACK_BRANCH, verdict: 'unchanged', mergeBaseCollapse: null }],
    beforeEdges: [
      { childBranch: STACK_BRANCH, parentBranch: MAIN_BRANCH, primary: true, childOid: ROOT_SHA },
    ],
    afterEdges: [
      { childBranch: STACK_BRANCH, parentBranch: MAIN_BRANCH, primary: true, childOid: null },
    ],
  }),
  apply_stack_restack: stackOperation,
  continue_stack_restack: stackOperation,
  skip_stack_restack_node: stackOperation,
  abort_stack_restack: (): StackOperation => ({ ...stackOperation(), state: { kind: 'aborted' } }),
  restore_stack_backup: (): StackBackupRestore => ({
    operationId: STACK_OPERATION_ID, stackId: STACK_ID, restoredRefs: [],
  }),
  refresh_stack_restore_checkouts: (): StackCheckoutRefresh => ({
    operationId: STACK_OPERATION_ID, stackId: STACK_ID, refreshedCheckouts: [],
  }),
  get_stack_operation: stackOperation,
  list_incomplete_stack_operations: (): StackOperation[] => [],
  list_recoverable_stack_operations: (): StackOperation[] => [],
  list_stack_restore_points: (): StackRestorePoint[] => [],
  get_stack_provider_projection: (): StackProviderProjection => ({
    stackId: STACK_ID, nativeChains: [], nativeChildByBranch: {},
    baseChains: [{ bottomToTopBranches: [STACK_BRANCH] }],
    changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
  }),
  get_stack_navigation_view: (): StackNavigationView => ({
    stackId: STACK_ID, branchName: STACK_BRANCH,
    position: { index: STACK_JOIN_POSITION_INDEX, count: STACK_JOIN_POSITION_COUNT },
    parents: [{ branchName: MAIN_BRANCH, changeRequestNumber: null }],
    children: [],
    join: {
      secondaryParents: [{ branchName: STACK_JOIN_PARENT_BRANCH, changeRequestNumber: null }],
      gateOpen: false,
    },
  }),
  detect_stack_merge: (): StackMergeDetection => ({ kind: 'notMerged' }),
  reparent_stack_onto_merged_upstream: (): StackEdge => ({ ...STACK_EDGE }),
  list_issue_tracker_connections: (): TrackerConnection[] => [],
  connect_issue_tracker: (): TrackerConnectOutcome => ({ kind: 'connected', connection: TRACKER_CONNECTION }),
  connect_jira_issue_tracker: unavailableQaCommand,
  disconnect_issue_tracker: (): null => null,
  get_issue_tracker_bindings: (): RepositoryTrackerBinding[] => [],
  put_issue_tracker_binding: (): null => null,
  remove_issue_tracker_binding: (): null => null,
  list_assigned_issue_tracker_issues: (): TrackerIssueListOutcome => ({ kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 0 }),
  list_open_issue_tracker_issues: (): TrackerIssueListOutcome => ({ kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 0 }),
  get_issue_tracker_preview: (): TrackerIssueOutcome => ({ kind: 'notFound', connectionId: TRACKER_CONNECTION.connectionId, issueId: 'NGG-303' }),
  get_cancellable_issue_tracker_preview: (): TrackerIssueOutcome => ({ kind: 'notFound', connectionId: TRACKER_CONNECTION.connectionId, issueId: 'NGG-303' }),
  warm_issue_tracker_previews: (): number => 0,
  cancel_issue_tracker_preview: (): null => null,
  get_jira_transitions: unavailableQaCommand,
  transition_jira_issue: unavailableQaCommand,
  comment_on_jira_issue: unavailableQaCommand,
  link_jira_pull_request: unavailableQaCommand,
  get_issue_tracker_asset: (): number[] => Array.from(atob(TRACKER_PNG), character => character.charCodeAt(0)),
  open_issue_tracker_issue: (): null => null,
  connect_provider: (): ProviderAccountView => ({
    connectionId: '', kind: 'gitHub', deployment: 'cloud', accountId: '', login: '',
    apiOrigin: '', webOrigin: '', serverVersion: null, providerAccountId: '',
  }),
  list_provider_accounts: (): ProviderAccountListing => ({ accounts: [], unavailable: [] }),
  list_provider_issues: (): ProviderIssuePage => ({ items: [], records: [], nextCursor: null }),
  get_provider_issue: (): ProviderIssue => ({ number: 0, id: '', title: '', author: '', state: 'open', assignee: null, assignees: [], labels: [], source: 'gitHub', webUrl: '', updatedAtMillis: null, description: null, commentCount: null }),
  get_provider_reference: unavailableQaCommand,
  open_provider_issue_in_browser: (): null => null,
  disconnect_provider: (): null => null,
  map_provider_repository: (): ProviderRepository => ({
    connectionId: '', remoteId: '', fullPath: '', webUrl: '', canWrite: false,
  }),
  map_linked_provider_repository: unavailableQaCommand,
  get_provider_review: (): ProviderReviewDetail => ({
    request: providerChangeRequest(),
    files: emptyPage<ProviderChangedFile>(),
    comments: emptyPage<ProviderReviewComment>(),
    checks: { ...emptyPage<ProviderCheck>(), diagnostics: [] },
    statuses: { ...emptyPage<ProviderCheck>(), diagnostics: [] },
    actions: [],
    diagnostics: [],
  }),
  get_provider_job_log: () => ({
    checkId: '', lines: [], truncated: false, byteLength: 0, ansiStripped: false,
    searchHits: [], searchHitsTruncated: false,
  }),
  load_provider_review_page: (): ProviderReviewPage => ({ kind: 'files', page: emptyPage<ProviderChangedFile>() }),
  submit_provider_review: (): ProviderReviewReceipt => ({ confirmed: false, receiptId: null, detail: '' }),
  sync_pull_requests: () => ({ kind: 'synced', pagesWalked: 0, status: 'complete', providerAccountId: '' }),
  list_cached_pull_requests: () => ({
    items: [], page: 1, limit: 0, returned: 0, truncated: false, freshness: { kind: 'offline' },
    providerAccountId: '',
  }),
  save_review_draft: () => ({
    id: '', pullRequestId: '', localRepositoryId: '', worktreeId: null,
    baseOid: HEAD_SHA, headOid: HEAD_SHA, state: 'drafting', verdict: 'pending',
    body: '', updatedAt: 0, comments: [],
  }),
  delete_draft_comment: (): boolean => false,
  discard_review_draft: (): null => null,
  submit_review_draft: () => ({ confirmed: false, receiptId: null, detail: '' }),
  reconcile_review_draft_submission: () => ({
    status: 'undetermined', posted: 0, expected: 0, detail: '',
  }),
  reconcile_review_draft_anchors: () => ({ outcomes: [] }),
  compute_anchor_context_hash: (): string => 'a'.repeat(64),
  confirm_review_draft_submission: (): null => null,
  reopen_unconfirmed_review_draft: (): null => null,
  list_saved_pr_views: () => ({
    views: [], rejected: [], limit: 0, truncated: false,
  }),
  upsert_saved_pr_view: () => ({
    id: '', providerAccountId: '', name: '', filter: { state: 'open' },
    sortOrder: 0, updatedAt: 0, origin: 'custom',
  }),
  delete_saved_pr_view: (): null => null,
  reorder_saved_pr_views: (): null => null,
  preview_saved_pr_view_matches: () => ({
    matched: 0, truncated: false, limit: 0,
  }),
  list_saved_pr_view_matches: () => ({ rows: [], truncated: false }),
  sweep_pull_request_inbox: () => ({ accounts: INBOX_ACCOUNTS, changed: false }),
  poll_pull_request_inbox: () => ({ changed: false, nextPollAfterSeconds: 60 }),
  list_pull_request_inbox: () => ({
    bucket: 'authored', items: [], authoredCount: 0, reviewRequestedCount: 0, truncated: false, accounts: INBOX_ACCOUNTS,
  }),
  list_saved_pr_inbox_filters: () => ({ filters: [], rejected: [], limit: 0, truncated: false }),
  upsert_saved_pr_inbox_filter: () => ({
    id: 'qa-saved-inbox-filter', name: 'QA inbox filter', filter: { query: null, includeDrafts: true }, sortOrder: 0, updatedAt: 0, origin: 'custom',
  }),
  delete_saved_pr_inbox_filter: (): null => null,
  get_pr_inbox_last_used_filter: (): null => null,
  set_pr_inbox_last_used_filter: () => ({
    bucket: 'authored', filter: { query: null, includeDrafts: true }, savedFilterId: null, updatedAt: 0,
  }),
  get_provider_oauth_availability: (): ProviderOAuthAvailability => ({ providers: [] }),
  begin_provider_sign_in: providerSignInStatus,
  poll_provider_sign_in: providerSignInStatus,
  cancel_provider_sign_in: providerSignInStatus,
  open_provider_sign_in_verification: (): null => null,
  get_feedback_kinds: (): FeedbackKind[] => [],
  submit_feedback: (): FeedbackReceipt => ({ issueId: '' }),
  capture_feedback_view: unavailableQaCommand,
  get_feedback_log_preview: unavailableQaCommand,
  validate_feedback_image: unavailableQaCommand,
  get_commit_graph: (): CommitGraph => ({ nodes: commits, layout: graphLayout }),
  get_message_insights: () => ({
    availability: 'unavailable', unavailableReason: 'repository', historyComplete: false,
    sampledCommits: 0, conventionalPercent: 0, conventional: false, scopes: [], ticketKeys: [],
    ticketPosition: null, subjectLengths: [], subjectLimit: null, suggestedType: null,
    suggestedScope: null, warnings: [],
  }),
  get_changelog: unavailableQaCommand,
  get_repository_pr_insights: unavailableQaCommand,
  get_repository_activity: unavailableQaCommand,
  get_ci_insights: unavailableQaCommand,
  get_repository_coupling: unavailableQaCommand,
  get_file_hotspots: unavailableQaCommand,
  get_ownership_gaps: unavailableQaCommand,
  inspect_context_target: unavailableQaCommand,
  get_file_history: unavailableQaCommand,
  search_history: unavailableQaCommand,
  get_file_blame: unavailableQaCommand,
  get_commit_index_status: (): HistoryIndexStatus => ({
    snapshot: HEAD_SHA, refs: [], indexedCount: commits.length, isComplete: true, totalCount: commits.length,
  }),
  get_commit_index_progress: (): HistoryIndexStatus => ({
    snapshot: HEAD_SHA, refs: [], indexedCount: commits.length, isComplete: true, totalCount: commits.length,
  }),
  get_commit_range: (): CommitRange => ({
    snapshot: HEAD_SHA, start: 0, nodes: commits, layout: graphLayout, indexedCount: commits.length, isComplete: true, layoutPending: false,
  }),
  get_commit_position: (): null => null,
  get_graph_date_map: unavailableQaCommand,
  get_graph_date_selection: unavailableQaCommand,
  get_graph_heat_range: unavailableQaCommand,
  get_commit_graph_page: (): GraphPage => ({
    snapshotId: HEAD_SHA, refs: [], nodes: commits, layout: graphLayout, openingRails: [], openLanes: {}, nextCursor: null, hasMore: false, truncation: null,
  }),
  get_commit_graph_refs_page: (): GraphRefsPage => ({ snapshotId: HEAD_SHA, refs: [], totalRefs: 0, nextOffset: null }),
  get_history_size: () => ({ status: 'unavailable', data: { reason: 'repository' } }),
  issue_job_sequence: (): number => {
    if (jobSequence >= MAX_JOB_SEQUENCE) throw { code: 'validation', message: 'job sequence is exhausted' } satisfies IpcError
    return ++jobSequence
  },
  get_job_progress: (): JobProgress => ({
    job: { queryKey: '', sequence: 0 }, phase: { kind: 'succeeded' }, completedUnits: 0, totalUnits: null,
  }),
  cancel_job: (): JobProgress => ({
    job: { queryKey: '', sequence: 0 },
    phase: { kind: 'cancelled', reason: 'requestedByUser', point: 'beforeExecution' },
    completedUnits: 0,
    totalUnits: null,
  }),
  list_branches: () => branches,
  preview_branch_integration: (): BranchIntegrationPreview => ({
    sourceRef: 'refs/heads/main', sourceOid: HEAD_SHA, candidates: [],
  }),
  list_branch_integration_sessions: (): BranchIntegrationSession[] => [],
  list_branch_integration_moved_commits: (): string[] => [],
  integrate_branches: (): BranchIntegrationOutcome => ({
    kind: 'applied', operation: 'fastForward', branchRef: 'refs/heads/main',
    previousOid: ROOT_SHA, resultOid: HEAD_SHA, movedCommits: 1,
    movedCommitIds: [HEAD_SHA], undoRef: 'refs/heads/main@{1}',
  }),
  get_branch_integration_conflicts: (): MergeConflict[] => [],
  resolve_branch_integration_conflicts: (): null => null,
  continue_branch_integration_merge: (): BranchIntegrationOutcome => ({
    kind: 'applied', operation: 'merge', branchRef: 'refs/heads/main',
    previousOid: ROOT_SHA, resultOid: HEAD_SHA, movedCommits: 1,
    movedCommitIds: [HEAD_SHA], undoRef: 'refs/heads/main@{1}',
  }),
  abort_branch_integration_merge: (): null => null,
  continue_branch_integration_rebase: (): BranchIntegrationOutcome => ({
    kind: 'applied', operation: 'rebase', branchRef: 'refs/heads/main',
    previousOid: ROOT_SHA, resultOid: HEAD_SHA, movedCommits: 1,
    movedCommitIds: [HEAD_SHA], undoRef: 'refs/heads/main@{1}',
  }),
  abort_branch_integration_rebase: (): null => null,
  undo_branch_integration: (): BranchIntegrationOutcome => ({
    kind: 'undone', branchRef: 'refs/heads/main',
    previousOid: HEAD_SHA, resultOid: ROOT_SHA,
  }),
  checkout_branch: (): CheckoutOutcome => ({ headOid: HEAD_SHA, branchName: MAIN_BRANCH, refusalReason: null }),
  checkout_commit: (): CheckoutOutcome => ({ headOid: HEAD_SHA, branchName: null, refusalReason: null }),
  get_commit_identity: (): null => null,
  create_commit: commitOutcome,
  amend_commit: commitOutcome,
  reset_branch: commitOutcome,
  revert_commit: commitOutcome,
  cherry_pick_commits: unavailableQaCommand,
  continue_cherry_pick: unavailableQaCommand,
  abort_cherry_pick: unavailableQaCommand,
  skip_cherry_pick: unavailableQaCommand,
  cherry_pick_in_progress: unavailableQaCommand,
  apply_history_edit: rebaseExecution,
  purge_history: purgeReport,
  undo_history_purge: undonePurgeReport,
  finalize_history_purge: (): null => null,
  list_history_purges: (): PurgeManifest[] => [],
  preview_destructive_operation: (): OperationConsequence => ({
    operation: { kind: 'resetHard', branchName: MAIN_BRANCH, targetOid: HEAD_SHA },
    discardedCommits: [], deletedRefs: [], discardedPaths: [], changedPaths: [],
    removedWorktreePaths: [], truncated: false, blockers: [],
  }),
  create_branch: (): null => null,
  delete_branch: (): null => null,
  classify_branch_hygiene: () => ({
    baseRef: 'main', baseRefName: 'main', baseTipOid: HEAD_SHA, entries: [],
  }),
  remove_branch_and_worktree: () => ({
    branchName: '', removedWorktreePath: null, backupRef: '',
  }),
  undo_branch_removal: () => ({ branchName: '', restoredTipOid: HEAD_SHA }),
  rename_branch: (): null => null,
  set_branch_upstream: (): null => null,
  create_tag: (): TagCreateOutcome => ({ tagName: '', tagOid: HEAD_SHA, targetOid: HEAD_SHA, annotated: false }),
  list_remotes: (): RemoteEntry[] => [],
  fetch_remote: (): FetchOutcome => ({ remoteName: '', updates: [] }),
  delete_remote_branch: (): DeleteRemoteBranchOutcome => ({ remoteName: '', branchName: MAIN_BRANCH, deletedRemoteOid: HEAD_SHA, warnings: [] }),
  push_branch: pushOutcome,
  push_refspec: pushOutcome,
  pull_branch: (): PullOutcome => ({
    branchName: null, remoteName: null, upstreamRef: null, previousOid: null, targetOid: null,
    headOid: null, status: 'upToDate', refusalReason: null, rebase: null,
  }),
  get_repository_status: () => status,
  get_repository_change_token: (): string => HEAD_SHA,
  get_repository_settings: (args): RepositorySettings => {
    if (typeof args?.repoPath !== 'string') {
      throw { code: 'validation', message: 'Missing repository path' } satisfies IpcError
    }
    return repositorySettings.get(args.repoPath) ?? DEFAULT_REPOSITORY_SETTINGS
  },
  set_repository_settings: (args): RepositorySettings => {
    if (typeof args?.repoPath !== 'string' || typeof args.structuralMergeEnabled !== 'boolean') {
      throw { code: 'validation', message: 'Missing structural merge setting' } satisfies IpcError
    }
    const settings = {
      ...(repositorySettings.get(args.repoPath) ?? DEFAULT_REPOSITORY_SETTINGS),
      structuralMergeEnabled: args.structuralMergeEnabled,
    }
    repositorySettings.set(args.repoPath, settings)
    return settings
  },
  get_repository_command_options: (args): RepositoryCommandOptions => {
    if (typeof args?.repoPath !== 'string') {
      throw { code: 'validation', message: 'Missing repository path' } satisfies IpcError
    }
    return repositoryCommandOptions.get(args.repoPath) ?? DEFAULT_REPOSITORY_COMMAND_OPTIONS
  },
  set_repository_command_options: (args): RepositoryCommandOptions => {
    if (typeof args?.repoPath !== 'string' || typeof args.options !== 'object' || args.options === null) {
      throw { code: 'validation', message: 'Missing repository command options' } satisfies IpcError
    }
    const options = args.options as RepositoryCommandOptions
    repositoryCommandOptions.set(args.repoPath, options)
    return options
  },
  set_os_sandbox_agents_enabled: (args): RepositorySettings => {
    if (typeof args?.repoPath !== 'string' || typeof args.enabled !== 'boolean') {
      throw { code: 'validation', message: 'Missing OS sandbox agent setting' } satisfies IpcError
    }
    const settings = {
      ...(repositorySettings.get(args.repoPath) ?? DEFAULT_REPOSITORY_SETTINGS),
      osSandboxAgentsEnabled: args.enabled,
    }
    repositorySettings.set(args.repoPath, settings)
    return settings
  },
  watch_repository: (): RepositoryWatchSubscription => ({
    subscription: 0, repoPath: DEFAULT_PATH, generation: 0, watchedDirectories: 0,
  }),
  unwatch_repository: (): null => null,
  list_submodules: (): SubmoduleListing => ({ entries: [], truncation: null, issues: [] }),
  inspect_submodule: (): SubmoduleInspection => ({ entry: submoduleEntry(), checkout: { kind: 'missing' } }),
  init_submodule: (): null => null,
  sync_submodule_url: (): null => null,
  update_submodule_to_recorded_commit: (): null => null,
  remove_submodule: (): null => null,
  list_stashes: (args): StashListing => stashListing(stashRepository(args)),
  save_stash: (args): StashEntry => saveStashFixture(args),
  apply_stash: (args): StashListing => mutateStashFixture(args, 'apply'),
  pop_stash: (args): StashListing => mutateStashFixture(args, 'pop'),
  drop_stash: (args): StashListing => mutateStashFixture(args, 'drop'),
  list_subtrees: (): SubtreeListing => ({ entries: [], complete: true, malformedCount: 0 }),
  add_subtree: (): SubtreeEntry => subtreeEntry(),
  pull_subtree: (): SubtreeEntry => subtreeEntry(),
  get_worktree_wip_diff: (): DiffFile[] => [],
  list_diff_files: (): DiffFileSummary[] => [],
  get_diff_file: (): DiffFile => ({
    context: null, contextUnavailableReason: null, oldPath: null, newPath: null,
    status: 'modified', binary: false, hunks: [],
  }),
  read_image_blob: unavailableQaCommand,
  get_diff_file_stats: (): DiffFileStats[] => [],
  get_diff_context: (): DiffLine[] => [],
  read_working_file: (): WorkingFileRead => ({ kind: 'unavailable', path: '', reason: 'missing' }),
  save_working_file: (): WorkingFileSave => ({
    path: '', version: { scope: '', identity: '', blobOid: HEAD_SHA, mode: 0 },
  }),
  stage_file: (): null => null,
  ignore_file: (): null => null,
  open_workdir_file: (): null => null,
  reveal_workdir_file: (): null => null,
  unstage_file: (): null => null,
  stage_hunk: (): null => null,
  unstage_hunk: (): null => null,
  discard_hunk: (): null => null,
  apply_patch: (): PatchApplyOutcome => ({ appliedPaths: [], conflictedPaths: [], skippedPaths: [] }),
  create_patch_from_commit: (): string => '',
  build_rebase_plan: rebasePlan,
  get_rebase_availability: (): RebaseAvailability => ({ kind: 'available' }),
  parse_rebase_plan: rebasePlan,
  execute_rebase_plan: rebaseExecution,
  continue_rebase_plan: rebaseExecution,
  list_rebase_recoveries: (): RebaseRecoveryListing => ({ entries: [] }),
  abort_rebase: (): RebaseRecovery => ({
    plan: rebasePlan(), execution: rebaseExecution(), phase: 'aborted',
    canContinue: false, canAbort: false, detail: '',
  }),
  get_merge_conflicts: (): MergeConflict[] => [],
  resolve_merge_conflicts: (): null => null,
  list_worktrees: (): Worktree[] => [],
  add_worktree: worktreeState,
  add_detached_worktree: worktreeState,
  remove_worktree: worktreeState,
  remove_worktree_registration: worktreeState,
  remove_worktree_with_branch: worktreeState,
  set_worktree_lock: worktreeState,
  prune_worktrees: (): WorktreePruneResult => ({
    cleanupRecovery: [], prunedRegistrations: [], recoveredStagedPaths: [],
    unrecoveredStagedPaths: [], stagedPathOutcomes: [],
  }),
  list_agent_worktree_leases: (): AgentWorktreeLease[] => [],
  break_agent_worktree_lease: (): null => null,
  get_worktree_state: worktreeState,
  get_worktree_states: (): WorktreeStateRead[] => [],
  get_worktree_view_state: (): WorktreeViewRead => ({ state: null, recovery: null }),
  patch_worktree_view_state: (): null => null,
  get_app_settings: (): AppSettings => ({
    general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: DEFAULT_UI_FONT_SIZE_PX, scalePercent: DEFAULT_INTERFACE_SCALE_PERCENT, contentWidth: 'fluid' },
    reviewOrder: defaultReviewOrderRules(),
    dependencyInsights: defaultDependencyInsightSettings(),
    branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true },
    diffLayout: 'unified',
  }),
  save_app_settings: (): null => null,
  analyze_dependencies: (args): DependencyInsightReport => dependencyInsightReport(args),
  get_dependency_insight: (): DependencyInsight => dependencyInsight(),
  compare_dependencies: (): DependencyComparison => ({
    baseProvenance: [], headProvenance: [],
    introduced: [], fixed: [], unchanged: [], added: [], removed: [], incomparable: [],
  }),
  get_advisory_corpus_status: (): AdvisoryCorpusStatus => advisoryCorpusStatus(),
  get_scheduled_advisory_corpus_status: (): null => null,
  sync_advisory_corpus: (args): AdvisoryCorpusSyncOutcome => {
    const request = args?.request
    const selected = typeof request === 'object' && request !== null && 'ecosystems' in request
      ? request.ecosystems : null
    if (!Array.isArray(selected) || selected.length === 0
      || selected.length > DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS.length
      || new Set(selected).size !== selected.length
      || !selected.every(ecosystem => ecosystem === 'npm' || ecosystem === 'cratesIo')) {
      throw { code: 'validation', message: QA_CORPUS_REQUEST_INVALID } satisfies IpcError
    }
    const ecosystems = selected as Ecosystem[]
    const status: AdvisoryCorpusStatus = { ...advisoryCorpusStatus(),
      provenance: { source: 'osvBulkExport', bundleRevisionSha256: QA_CORPUS_REVISION,
        fetchedAtMillis: Date.now(), freshness: 'fresh' },
      recordCount: ecosystems.length * QA_CORPUS_RECORDS_PER_ECOSYSTEM,
      occupiedBytes: QA_CORPUS_RECORDS_PER_ECOSYSTEM,
      countsByEcosystem: ecosystems.map(ecosystem => ({ ecosystem, count: QA_CORPUS_RECORDS_PER_ECOSYSTEM })),
    }
    return { status, ecosystems: status.countsByEcosystem.map(row => ({ ecosystem: row.ecosystem,
      status: { ...status, recordCount: row.count, countsByEcosystem: [row] } })),
      imported: status.countsByEcosystem.map(row => row.ecosystem), failures: [] }
  },
  scan_dependencies_online: (args): DependencyInsightReport => dependencyInsightReport(args),
  save_preview_proposal: unavailableQaCommand,
  authorize_preview_configuration: unavailableQaCommand,
  revoke_preview_authorization: unavailableQaCommand,
  get_preview_configuration: () => ({ kind: 'unavailable', value: 'repository' }),
  resolve_preview_identity: () => ({ kind: 'unavailable', value: 'repository' }),
  start_preview: () => ({ kind: 'unavailable', value: 'repository' }),
  get_preview_session: () => ({ kind: 'unavailable', value: 'session' }),
  stop_preview: () => ({ kind: 'unavailable', value: 'session' }),
  open_preview_webview: unavailableQaCommand,
  set_preview_viewport: unavailableQaCommand,
  navigate_preview: unavailableQaCommand,
  close_preview_webview: unavailableQaCommand,
  get_preview_adapter: () => ({
    status: 'unavailable', adapterName: null, adapterVersion: null, buildMode: null,
    capabilities: [], instances: [], routeCandidates: [],
  }),
  focus_preview_instance: (): null => null,
  read_preview_configuration_source: () => ({ kind: 'unavailable', value: 'repository' }),
  export_preview_configuration: (): string => '',
  write_preview_configuration: () => ({ kind: 'unavailable', value: 'repository' }),
  approve_preview_configuration: (): null => null,
  get_workspace_session: (): null => null,
  save_workspace_session: (): null => null,
  get_store_identity: (): StoreIdentity => ({
    fileName: 'state.redb', schemaVersion: 25, commitGraphCacheRows: commits.length,
    worktreeViewStateRows: 0, appSettingsRows: 1, workspaceSessionRows: 1,
  }),
  get_application_identity: (): ApplicationIdentity => ({ name: 'GitVane', version: '0.0.0-qa' }),
  open_repository: (): { kind: 'local'; path: string } | null => control.dialogPath === null
    ? null
    : { kind: 'local', path: control.dialogPath },
  pick_clone_destination: (): string | null => control.dialogPath,
  canonicalize_repository_path: (args): string => {
    if (typeof args?.path !== 'string') throw { code: 'validation', message: CANONICALIZE_PATH_REQUIRED } satisfies IpcError
    return args.path
  },
  probe_repository_path: (args): boolean => args?.path === DEFAULT_PATH,
  list_repository_grants: (): RepositoryGrantList => ({ grants: [], unreadableCount: 0 }),
  revoke_repository_grant: (): boolean => false,
  resolve_repository_provider_link: (): ForwardRepositoryLinkOutcome => ({
    resolution: { kind: 'resolved', repository: LINKED_PROVIDER_REPOSITORY },
    unrecognizedRemotes: [],
    unconnectedHosts: [],
  }),
  resolve_review_tab_repository: (): ReviewTabRepositoryResolution => ({ localRepositoryId: 'qa-repo-id', repoPath: DEFAULT_PATH, grantRecoveryCount: 0 }),
  link_review_tab_repository: (): null => null,
  resolve_review_pull_request_id: (): string => '',
  resolve_merge_base: (): string => HEAD_SHA,
  resolve_remote_branch_review: (): ResolveRemoteBranchReviewResolution => ({
    kind: 'resolved',
    review: WORKSPACE_REVIEW,
  }),
  resolve_local_repository_for_provider_remote: (): ReverseRepositoryLinkResolution => ({
    kind: 'resolved',
    localRepositoryId: 'qa-repo-id',
  }),
  resolve_local_repository_id: (): string => DEFAULT_PATH,
  open_change_request_in_browser: (): null => null,
  check_start_pull_request: (): null => null,
  start_pull_request_in_browser: (): null => null,
  register_window: (): null => null,
  connect: (): RemoteConnectionCatalog => ({
    schemaVersion: 0, sessionId: '', incarnation: '', daemonVersion: '', repositories: [], resourceBundleStatus: 'unknown',
    resourceStagingJob: { queryKey: '', sequence: 0 },
  }),
  close_window: (): null => { resetWorkerFixture(); return null },
  list_remote_worker_profiles: () => workerProfiles(),
  provision_remote_worker_resources: (): ResourceBundleStatus => 'missing',
  launch_remote_worker: (args) => launchWorker(args),
  subscribe_remote_worker_output: (args) => subscribeWorker(args),
  acknowledge_remote_worker_output: (args) => acknowledgeWorker(args),
  list_ssh_config_hosts: (): SshConfigHosts => ({ schemaVersion: 0, hosts: [] }),
  list_remote_directory: (): RemoteDirectoryListing => ({
    schemaVersion: 0, path: '', entries: [], truncated: false, omittedEntries: 0,
  }),
  remote_host_specs: (): RemoteHostSpecs => ({
    schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 17179869184, osKernel: 'Linux 6.9.0 x86_64',
  }),
  start_remote_clone: (): CloneStartOutcome => ({ jobId: '', destination: '' }),
  cancel_remote_clone: (): CloneCancelOutcome => ({ jobId: '', accepted: false }),
  start_local_clone: (): CloneStartOutcome => ({ jobId: '', destination: '' }),
  cancel_local_clone: (): CloneCancelOutcome => ({ jobId: '', accepted: false }),
  prepare_remote_deployment_consent: (): RemoteDeploymentConsentRequest => ({
    schemaVersion: 0, host: '', user: null, port: 0, remoteStagingPath: '',
    remoteExecutableName: '', remoteRuntimePath: '', artifacts: [], resources: [], resourceBundleStatus: 'missing',
    runsAsInvokingSshUser: false, stagingRemovedAfterLaunch: false,
    stagingMayRemainAfterInterruptedUpload: false,
  }),
  prepare_remote_worker_consent: (): RemoteDeploymentConsentRequest => ({
    schemaVersion: 0, host: '', user: null, port: 0, remoteStagingPath: '',
    remoteExecutableName: '', remoteRuntimePath: '', artifacts: [], resources: [], resourceBundleStatus: 'missing',
    runsAsInvokingSshUser: false, stagingRemovedAfterLaunch: false,
    stagingMayRemainAfterInterruptedUpload: false,
  }),
  grant_remote_deployment_consent: (): RemoteDeploymentConsentGrant => ({
    schemaVersion: 0, host: '', user: null, port: 0, artifacts: [], grantedAtUnixSeconds: 0,
  }),
  revoke_remote_deployment_consent: (): boolean => false,
  list_remote_deployment_consent: (): RemoteDeploymentConsentList => ({
    schemaVersion: 0, grants: [], unreadableCount: 0,
  }),
}

export const internals = {
  async invoke(command: string, args?: Record<string, unknown>) {
    log.push({ command, args: (CREDENTIAL_COMMANDS.has(command) || command === 'launch_remote_worker' || command === 'subscribe_remote_worker_output') ? { credentialsRedacted: true } : structuredClone(args) })
    const failure = failures.get(command)
    if (failure) throw structuredClone(failure)
    if (!Object.hasOwn(fixtures, command)) {
      throw { code: 'ipc', message: noFixtureMessage(command) } satisfies IpcError
    }
    return structuredClone(fixtures[command](args))
  },
  transformCallback(callback: Callback, once = false) {
    const id = ++callbackId
    callbacks.set(id, (value) => {
      if (once) callbacks.delete(id)
      callback(value)
    })
    return id
  },
  unregisterCallback(id: number) {
    callbacks.delete(id)
  },
  runCallback(id: number, value: unknown) {
    const callback = callbacks.get(id)
    if (!callback) throw new Error(`NGG-62: unknown callback ${id}`)
    callback(value)
  },
  metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
}

declare global {
  interface Window {
    __NGG_QA__: typeof control
  }
}

if (import.meta.env.DEV && import.meta.env.MODE === QA_MODE) {
  if ('__TAURI_INTERNALS__' in window) {
    throw new Error('NGG-62: refusing to replace an existing Tauri runtime')
  }
  Object.defineProperty(window, '__TAURI_INTERNALS__', { value: internals })
  window.__NGG_QA__ = control
}
