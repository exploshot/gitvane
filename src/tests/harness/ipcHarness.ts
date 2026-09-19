import { vi } from 'vitest'

import type { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'

// NGG-62: `Commands` is a TYPE QUERY on the real generated bindings module,
// erased at compile time (the `import type` above never touches the runtime
// module, so this file never calls real `invoke`). Every command name below
// is therefore checked against whatever `src/types/generated/bindings.ts`
// actually exports right now, not a copy of it.
type Commands = typeof commands
export type CommandName = keyof Commands
export type CommandFixture<K extends CommandName> =
  (...args: Parameters<Commands[K]>) => ReturnType<Commands[K]>
export type CommandFixtures = { [K in CommandName]: CommandFixture<K> }

export function noFixtureMessage(name: string): string {
  return `NGG-62: no fixture registered for IPC command "${name}" ` +
    '(src/tests/harness/ipcHarness.ts) - a missing fixture is a test ' +
    'failure, not a silent pass'
}

// A `{status:'error', error}` value is a member of `Result<T, IpcError>`
// for every T, so this satisfies ANY command's specific return type without
// an `any`/`as` escape hatch - the mapped type below still forces every key
// of `Commands` to be present, so a command removed or renamed upstream
// breaks this file at compile time, and a newly added command is missing a
// required property until it is listed here.
function notFixtured<K extends CommandName>(name: K): CommandFixture<K> {
  return vi.fn(async (): Promise<{ status: 'error'; error: IpcError }> => ({
    status: 'error',
    error: { code: 'ipc', message: noFixtureMessage(name) },
  })) as unknown as CommandFixture<K>
}

const DEFAULT_FIXTURES: CommandFixtures = {
  listStacksForRepository: notFixtured('listStacksForRepository'),
  getStack: notFixtured('getStack'),
  previewStackRestack: notFixtured('previewStackRestack'),
  applyStackRestack: notFixtured('applyStackRestack'),
  continueStackRestack: notFixtured('continueStackRestack'),
  skipStackRestackNode: notFixtured('skipStackRestackNode'),
  abortStackRestack: notFixtured('abortStackRestack'),
  restoreStackBackup: notFixtured('restoreStackBackup'),
  refreshStackRestoreCheckouts: notFixtured('refreshStackRestoreCheckouts'),
  getStackOperation: notFixtured('getStackOperation'),
  listIncompleteStackOperations: notFixtured('listIncompleteStackOperations'),
  listRecoverableStackOperations: notFixtured('listRecoverableStackOperations'),
  createStack: notFixtured('createStack'),
  updateStack: notFixtured('updateStack'),
  deleteStack: notFixtured('deleteStack'),
  previewStackImport: notFixtured('previewStackImport'),
  confirmStackImport: notFixtured('confirmStackImport'),
  reconcileStack: notFixtured('reconcileStack'),
  getStackProviderProjection: notFixtured('getStackProviderProjection'),
  getStackNavigationView: notFixtured('getStackNavigationView'),
  detectStackMerge: notFixtured('detectStackMerge'),
  reparentStackOntoMergedUpstream: notFixtured('reparentStackOntoMergedUpstream'),
  classifyBranchHygiene: notFixtured('classifyBranchHygiene'),
  removeBranchAndWorktree: notFixtured('removeBranchAndWorktree'),
  undoBranchRemoval: notFixtured('undoBranchRemoval'),

  listIssueTrackerConnections: notFixtured('listIssueTrackerConnections'),
  connectIssueTracker: notFixtured('connectIssueTracker'),
  disconnectIssueTracker: notFixtured('disconnectIssueTracker'),
  getIssueTrackerBindings: notFixtured('getIssueTrackerBindings'),
  putIssueTrackerBinding: notFixtured('putIssueTrackerBinding'),
  removeIssueTrackerBinding: notFixtured('removeIssueTrackerBinding'),
  getIssueTrackerPreview: notFixtured('getIssueTrackerPreview'),
  getIssueTrackerAsset: notFixtured('getIssueTrackerAsset'),
  openIssueTrackerIssue: notFixtured('openIssueTrackerIssue'),

  connectProvider: notFixtured('connectProvider'),
  listProviderAccounts: notFixtured('listProviderAccounts'),
  disconnectProvider: notFixtured('disconnectProvider'),
  listProviderRepositories: notFixtured('listProviderRepositories'),
  mapProviderRepository: notFixtured('mapProviderRepository'),
  listProviderChangeRequests: notFixtured('listProviderChangeRequests'),
  getProviderReview: notFixtured('getProviderReview'),
  loadProviderReviewPage: notFixtured('loadProviderReviewPage'),
  submitProviderReview: notFixtured('submitProviderReview'),
  getProviderJobLog: notFixtured('getProviderJobLog'),
  syncPullRequests: notFixtured('syncPullRequests'),
  listCachedPullRequests: notFixtured('listCachedPullRequests'),
  getPullRequestDetails: notFixtured('getPullRequestDetails'),
  saveReviewDraft: notFixtured('saveReviewDraft'),
  deleteDraftComment: notFixtured('deleteDraftComment'),
  discardReviewDraft: notFixtured('discardReviewDraft'),
  submitReviewDraft: notFixtured('submitReviewDraft'),
  reconcileReviewDraftAnchors: notFixtured('reconcileReviewDraftAnchors'),
  computeAnchorContextHash: notFixtured('computeAnchorContextHash'),
  confirmReviewDraftSubmission: notFixtured('confirmReviewDraftSubmission'),
  reopenUnconfirmedReviewDraft: notFixtured('reopenUnconfirmedReviewDraft'),

  listSavedPrViews: notFixtured('listSavedPrViews'),
  upsertSavedPrView: notFixtured('upsertSavedPrView'),
  deleteSavedPrView: notFixtured('deleteSavedPrView'),
  reorderSavedPrViews: notFixtured('reorderSavedPrViews'),
  previewSavedPrViewMatches: notFixtured('previewSavedPrViewMatches'),

  sweepPullRequestInbox: notFixtured('sweepPullRequestInbox'),
  pollPullRequestInbox: notFixtured('pollPullRequestInbox'),
  listPullRequestInbox: notFixtured('listPullRequestInbox'),
  listSavedPrInboxFilters: notFixtured('listSavedPrInboxFilters'),
  upsertSavedPrInboxFilter: notFixtured('upsertSavedPrInboxFilter'),
  deleteSavedPrInboxFilter: notFixtured('deleteSavedPrInboxFilter'),
  reorderSavedPrInboxFilters: notFixtured('reorderSavedPrInboxFilters'),
  getPrInboxLastUsedFilter: notFixtured('getPrInboxLastUsedFilter'),
  setPrInboxLastUsedFilter: notFixtured('setPrInboxLastUsedFilter'),

  getProviderOauthAvailability: notFixtured('getProviderOauthAvailability'),
  beginProviderSignIn: notFixtured('beginProviderSignIn'),
  pollProviderSignIn: notFixtured('pollProviderSignIn'),
  cancelProviderSignIn: notFixtured('cancelProviderSignIn'),
  openProviderSignInVerification: notFixtured('openProviderSignInVerification'),
  getFeedbackKinds: notFixtured('getFeedbackKinds'),
  submitFeedback: notFixtured('submitFeedback'),
  getCommitGraph: notFixtured('getCommitGraph'),
  getCommitIndexStatus: notFixtured('getCommitIndexStatus'),
  getCommitIndexProgress: notFixtured('getCommitIndexProgress'),
  getCommitRange: notFixtured('getCommitRange'),
  getCommitPosition: notFixtured('getCommitPosition'),
  getCommitGraphPage: notFixtured('getCommitGraphPage'),
  getJobProgress: notFixtured('getJobProgress'),
  cancelJob: notFixtured('cancelJob'),
  listBranches: notFixtured('listBranches'),
  checkoutBranch: notFixtured('checkoutBranch'),
  getCommitIdentity: notFixtured('getCommitIdentity'),
  createCommit: notFixtured('createCommit'),
  amendCommit: notFixtured('amendCommit'),
  resetBranch: notFixtured('resetBranch'),
  revertCommit: notFixtured('revertCommit'),
  applyHistoryEdit: notFixtured('applyHistoryEdit'),
  previewDestructiveOperation: notFixtured('previewDestructiveOperation'),
  createBranch: notFixtured('createBranch'),
  deleteBranch: notFixtured('deleteBranch'),
  renameBranch: notFixtured('renameBranch'),
  setBranchUpstream: async () => ({ status: 'ok', data: null }),
  createTag: notFixtured('createTag'),
  listRemotes: notFixtured('listRemotes'),
  fetchRemote: notFixtured('fetchRemote'),
  pushBranch: notFixtured('pushBranch'),
  pullBranch: notFixtured('pullBranch'),
  getRepositoryStatus: notFixtured('getRepositoryStatus'),
  getRepositoryChangeToken: notFixtured('getRepositoryChangeToken'),
  watchRepository: notFixtured('watchRepository'),
  unwatchRepository: notFixtured('unwatchRepository'),
  listSubmodules: notFixtured('listSubmodules'),
  inspectSubmodule: notFixtured('inspectSubmodule'),
  initSubmodule: notFixtured('initSubmodule'),
  syncSubmoduleUrl: notFixtured('syncSubmoduleUrl'),
  updateSubmoduleToRecordedCommit: notFixtured('updateSubmoduleToRecordedCommit'),
  removeSubmodule: notFixtured('removeSubmodule'),
  listStashes: notFixtured('listStashes'),
  saveStash: notFixtured('saveStash'),
  applyStash: notFixtured('applyStash'),
  popStash: notFixtured('popStash'),
  dropStash: notFixtured('dropStash'),
  listSubtrees: notFixtured('listSubtrees'),
  addSubtree: notFixtured('addSubtree'),
  pullSubtree: notFixtured('pullSubtree'),
  getDiff: notFixtured('getDiff'),
  listDiffFiles: notFixtured('listDiffFiles'),
  getDiffFile: notFixtured('getDiffFile'),
  getDiffFileStats: notFixtured('getDiffFileStats'),
  getDiffContext: notFixtured('getDiffContext'),
  readWorkingFile: notFixtured('readWorkingFile'),
  saveWorkingFile: notFixtured('saveWorkingFile'),
  stageFile: notFixtured('stageFile'),
  ignoreFile: notFixtured('ignoreFile'),
  openWorkdirFile: notFixtured('openWorkdirFile'),
  revealWorkdirFile: notFixtured('revealWorkdirFile'),
  unstageFile: notFixtured('unstageFile'),
  stageHunk: notFixtured('stageHunk'),
  unstageHunk: notFixtured('unstageHunk'),
  discardHunk: notFixtured('discardHunk'),
  applyPatch: notFixtured('applyPatch'),
  buildRebasePlan: notFixtured('buildRebasePlan'),
  parseRebasePlan: notFixtured('parseRebasePlan'),
  executeRebasePlan: notFixtured('executeRebasePlan'),
  continueRebasePlan: notFixtured('continueRebasePlan'),
  listRebaseRecoveries: notFixtured('listRebaseRecoveries'),
  abortRebase: notFixtured('abortRebase'),
  getMergeConflicts: notFixtured('getMergeConflicts'),
  resolveMergeConflicts: notFixtured('resolveMergeConflicts'),
  listWorktrees: notFixtured('listWorktrees'),
  addWorktree: notFixtured('addWorktree'),
  removeWorktree: notFixtured('removeWorktree'),
  removeWorktreeWithBranch: notFixtured('removeWorktreeWithBranch'),
  setWorktreeLock: notFixtured('setWorktreeLock'),
  pruneWorktrees: notFixtured('pruneWorktrees'),
  listAgentWorktreeLeases: notFixtured('listAgentWorktreeLeases'),
  breakAgentWorktreeLease: notFixtured('breakAgentWorktreeLease'),
  getWorktreeState: notFixtured('getWorktreeState'),
  getWorktreeViewState: notFixtured('getWorktreeViewState'),
  saveWorktreeViewState: notFixtured('saveWorktreeViewState'),
  getRepositoryConfiguration: notFixtured('getRepositoryConfiguration'),
  putRepositoryConfiguration: notFixtured('putRepositoryConfiguration'),
  getAccountRegistry: notFixtured('getAccountRegistry'),
  putAccountRegistry: notFixtured('putAccountRegistry'),
  getAppSettings: notFixtured('getAppSettings'),
  saveAppSettings: notFixtured('saveAppSettings'),
  getWorkspaceSession: notFixtured('getWorkspaceSession'),
  saveWorkspaceSession: notFixtured('saveWorkspaceSession'),
  getStoreIdentity: notFixtured('getStoreIdentity'),
  getApplicationIdentity: notFixtured('getApplicationIdentity'),
  openRepository: notFixtured('openRepository'),
  listRepositoryGrants: notFixtured('listRepositoryGrants'),
  revokeRepositoryGrant: notFixtured('revokeRepositoryGrant'),
  resolveRepositoryProviderLink: notFixtured('resolveRepositoryProviderLink'),
  resolveReviewTabRepository: notFixtured('resolveReviewTabRepository'),
  resolveLocalRepositoryForProviderRemote: notFixtured('resolveLocalRepositoryForProviderRemote'),
  registerWindow: notFixtured('registerWindow'),
  listRemoteWorkerProfiles: notFixtured('listRemoteWorkerProfiles'),
  launchRemoteWorker: notFixtured('launchRemoteWorker'),
  subscribeRemoteWorkerOutput: notFixtured('subscribeRemoteWorkerOutput'),
  acknowledgeRemoteWorkerOutput: notFixtured('acknowledgeRemoteWorkerOutput'),
  connect: notFixtured('connect'),
  closeWindow: notFixtured('closeWindow'),
  listSshConfigHosts: notFixtured('listSshConfigHosts'),
  listRemoteDirectory: notFixtured('listRemoteDirectory'),
  remoteHostSpecs: notFixtured('remoteHostSpecs'),
  startRemoteClone: notFixtured('startRemoteClone'),
  cancelRemoteClone: notFixtured('cancelRemoteClone'),
  startLocalClone: notFixtured('startLocalClone'),
  cancelLocalClone: notFixtured('cancelLocalClone'),
  prepareRemoteDeploymentConsent: notFixtured('prepareRemoteDeploymentConsent'),
  grantRemoteDeploymentConsent: notFixtured('grantRemoteDeploymentConsent'),
  revokeRemoteDeploymentConsent: notFixtured('revokeRemoteDeploymentConsent'),
  listRemoteDeploymentConsent: notFixtured('listRemoteDeploymentConsent'),
}

// NGG-62: population floor independent of DEFAULT_FIXTURES itself - see
// src/tests/harness/__tests__/ipcHarness.spec.ts for the runtime population
// assertion against the real generated bindings module (not this literal).
export const KNOWN_COMMAND_COUNT_FLOOR = 20

export function buildIpcCommands(overrides: Partial<CommandFixtures> = {}): CommandFixtures {
  return { ...DEFAULT_FIXTURES, ...overrides }
}
