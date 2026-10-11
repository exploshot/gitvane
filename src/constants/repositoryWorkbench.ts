export const REPO_LAYOUT = {
  explorer: 220, inspector: 320, diff: 360, rail: 44,
  minExplorer: 160, maxExplorer: 420, minInspector: 230, maxInspector: 520,
  minDiff: 140, maxDiff: 640, minGraph: 180, graphHeightRatio: 0.25, viewbar: 36, resizeStep: 12,
} as const

// NGG-276: GcResizeHandle's gutter width and pointer hit area (must stay
// >= the pre-gutter 5px bar + 2x3px hit padding = 11px total).
export const RESIZE_HANDLE_GUTTER_TOKEN = '--gc-size-11'
export const RESIZE_HANDLE_MIN_HIT_AREA_PX = 11

export const WORKBENCH_COPY = {
  fileDiffError: (path: string, reason: string) => `${path}: ${reason}`,
  history: 'History', changes: 'Changes', search: 'Search commits',
  searchScope: 'Searches the loaded history. Commits outside this history are not included.',
  unknownCount: '…',
  refresh: 'Refresh', fetch: 'Fetch', pull: 'Pull', push: 'Push',
  transportUnavailable: 'Remote operations are not connected yet.',
  inspector: 'Selection', collapseInspector: 'Collapse inspector', expandInspector: 'Expand inspector',
  resizeExplorer: 'Resize Explorer', resizeInspector: 'Resize inspector', resizeDiff: 'Resize diff',
  historyActions: 'History actions',
  closeDiff: 'Close diff', focusDiff: 'Expand diff', restoreDiff: 'Restore graph',
  unified: 'Unified', split: 'Split', viewMode: 'Diff view', staged: 'Staged', unstaged: 'Unstaged',
  loading: 'Loading changes…', retry: 'Retry', unstagedEmpty: 'No unstaged changes.', stagedEmpty: 'No staged changes.',
  chooseFile: 'Select a file to inspect its diff.', worktree: 'Worktree changes',
  openWorktree: 'Open worktree', inspecting: 'Inspection only · active workspace unchanged',
  settings: 'Repository settings', back: 'Back to repository', general: 'General', integrations: 'Integrations',
  agents: 'Agent accounts', rules: 'Rules, skills & MCP', access: 'Repository access', path: 'Repository path', branch: 'Current branch',
  submodules: 'Submodules & subtrees',
  detached: 'Detached HEAD', remotes: 'Remotes', noRemotes: 'No remotes configured',
  structuralMerge: 'Structural merge resolution', structuralMergeEnabled: 'Enabled',
  structuralMergeDisabled: 'Disabled', structuralMergeLoading: 'Loading structural merge setting…',
  structuralMergeFailed: 'Could not load the structural merge setting.',
  osSandboxAgentsDescription: 'Allow agents to use an OS sandbox when a microVM is unavailable. This provides weaker isolation. Agent access remains limited to its worktree, and network access is denied.',
  osSandboxAgentsEnabled: 'OS sandbox fallback enabled',
  osSandboxAgentsDisabled: 'OS sandbox fallback disabled',
  osSandboxAgentsLoading: 'Loading OS sandbox setting…',
  osSandboxAgentsFailed: 'Could not load the OS sandbox setting.',
  repositoryUnavailable: 'Repository unavailable',
  providerUnknown: 'Provider not available',
  providerGitHub: 'GitHub', providerGitLab: 'GitLab',
  providerNotConnected: 'Not connected',
  providerConnected: (logins: string) => `Connected as ${logins}`,
  providerLoading: 'Checking connected accounts…',
  remoteLoading: 'Loading remotes…',
  providerLoadFailed: 'Could not load connected accounts.',
  integrationUnavailable: 'Forge URLs, issue connections and account configuration are not exposed by the application yet.',
  agentUnavailable: 'AgentQ remains a separate prototype. Agent accounts and verified run links are not connected to this repository view yet.',
  rulesUnavailable: 'Repository rules, skills and MCP settings do not have a storage interface yet.',
  noRepository: 'Open a repository to inspect its settings.',
  worktreeMissing: 'This worktree is no longer available. Refresh the worktree list.',
  invalidDiff: 'The application returned invalid diff data.',
  diffFailed: 'Could not load the worktree diff.',
  compactNotice: 'Appearance is shared across the application.',
} as const
export const REPO_SETTINGS_TABS = ['general', 'integrations', 'agents', 'rules', 'access', 'submodules'] as const
export type RepoSettingsTab = typeof REPO_SETTINGS_TABS[number]
export type WorkingComparison = 'workdirToIndex' | 'indexToHead'

export interface WorkingListScope {
  repoPath: string
  target: string
}
export type DiffMode = 'unified' | 'split'

export const REPO_PANE_FOCUS = {
  explorer: { pane: '.explorer-column', toggle: '[data-ui="explorer-toggle-collapse"]' },
  inspector: { pane: '.repo-inspector', toggle: '[data-ui="repo.inspector.toggle"]' },
} as const

export const REPO_DIFF_RETURN_FOCUS = {
  diff: '[data-ui="repo.diff"]',
  historicalFile: '.repo-inspector [data-commit-file-row][data-selected="true"]',
  workingFile: '.working-changes [data-working-tree-row][data-selected="true"] > button',
  history: '[data-ui="repo.history"]',
  changes: '[data-ui="repo.changes"]',
} as const
