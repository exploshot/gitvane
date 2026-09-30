import type { RemoteHostSpecs } from '@/types/generated/bindings'

// see NGG-244: names the divisor so 1073741824 never appears as a bare
// literal at a formatting call site.
export const HOST_SPECS_BYTES_PER_GIBIBYTE = 1024 ** 3
const HOST_SPECS_MEMORY_FRACTION_DIGITS = 1

export function formatHostMemoryGibibytes(totalMemoryBytes: number): string {
  return `${(totalMemoryBytes / HOST_SPECS_BYTES_PER_GIBIBYTE).toFixed(HOST_SPECS_MEMORY_FRACTION_DIGITS)} GiB`
}

export const EXPLORER_COPY = {
  heading: 'Explorer',
  collapse: 'Collapse Explorer',
  expand: 'Expand Explorer',
  references: 'References',
  filter: 'Filter every section',
  filterPlaceholder: 'Filter…',
  noMatches: 'No matching entries',
  settings: 'Repository settings',
  newBranch: 'New branch',
  fetchAll: 'Fetch all remotes',
  fetch: 'Fetch',
  fetchRemote: (remote: string) => `Fetch ${remote}`,
  moreActions: 'More repository actions',
  countUnknown: '—',
  revealHead: 'Scroll the graph to HEAD',
  headChip: (branch: string, status: string) => `Scroll the graph to HEAD, ${branch}, ${status}`,
  headLoading: 'Loading HEAD…',
  providerUnknown: 'Provider unknown',
  providerGitHub: 'GitHub',
  remoteMetadataError: 'Remote details could not be loaded.',
  retry: 'Retry',
  remoteDetails: (host: string, path: string) => `${host} · ${path}`,
  statusUnknown: 'Status unavailable',
  branchesLoading: 'Loading branches…',
  remotesLoading: 'Loading remotes…',
  statusUnknownMarker: '…',
  missing: 'Worktree missing',
  inspectUnloaded: 'View changes',
  clean: 'Clean',
  noUpstream: 'No upstream configured',
  tracking: (upstream: string, ahead: number, behind: number) => `Tracks ${upstream}. ${ahead} ${ahead === 1 ? 'commit' : 'commits'} ahead, ${behind} ${behind === 1 ? 'commit' : 'commits'} behind the last fetched upstream.`,
  branchDescription: (branch: string, tracking: string) => `${branch} · ${tracking}`,
  trackedBy: (branch: string, ahead: number, behind: number) => `Tracked by ${branch}, ${ahead} ${ahead === 1 ? 'commit' : 'commits'} ahead, ${behind} ${behind === 1 ? 'commit' : 'commits'} behind.`,
  inspect: (path: string) => `Inspect worktree: ${path}`,
  changed: (count: number) => `${count} ${count === 1 ? 'change' : 'changes'}`,
  remoteHostHeading: 'Remote host',
  daemonVersion: (version: string) => `Daemon ${version}`,
  activeRepositories: (count: number) => `${count} ${count === 1 ? 'repository' : 'repositories'} open`,
  // see NGG-244: distinct copy per explicit host-specs state - never a
  // shared fallback string standing in for loading/failed/unknown.
  hostSpecsUnknown: 'Host specs not requested yet.',
  hostSpecsLoading: 'Loading host specs…',
  hostSpecsFailed: (message: string) => `Host specs unavailable: ${message}`,
  hostSpecsSummary: (specs: RemoteHostSpecs) =>
    `${specs.cpuCount} ${specs.cpuCount === 1 ? 'core' : 'cores'} · ${formatHostMemoryGibibytes(specs.totalMemoryBytes)} · ${specs.osKernel}`,
  switchToRepository: (label: string) => `Switch to ${label}`,
} as const

export const EXPLORER_UNCHANGED_STATUSES = ['unmodified', 'ignored'] as const
export const EXPLORER_SCROLL_START = 0

export const EXPLORER_REF_ROW_HEIGHT_PX = 28
export const EXPLORER_LIST_OVERSCAN_ROWS = 8
export const EXPLORER_TREE_INDENT_PX = 14
export const EXPLORER_TREE_INSET_PX = 8
export const EXPLORER_REF_PATH_SEPARATOR = '/'
export const EXPLORER_FETCH_PRUNE = true
export const EXPLORER_FETCH_DOWNLOAD_TAGS = true

export const EXPLORER_SECTION_IDS = [
  'remote-host', 'local', 'remotes', 'tags', 'stashes', 'worktrees', 'submodules', 'subtrees',
] as const
export type ExplorerSectionId = typeof EXPLORER_SECTION_IDS[number]
export const EXPLORER_PR_VIEWS_EXPANSION_KEY = 'section:pr-views'
export const WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES = 64 * 1024
export const WORKTREE_VIEW_STATE_CANONICAL_PATH_MAX_BYTES = 4096
export const WORKTREE_VIEW_STATE_JSON_ESCAPE_MAX_BYTES_PER_SOURCE_BYTE = 6
export const WORKTREE_VIEW_STATE_CANONICAL_PATH_HEADROOM_BYTES =
  WORKTREE_VIEW_STATE_CANONICAL_PATH_MAX_BYTES * WORKTREE_VIEW_STATE_JSON_ESCAPE_MAX_BYTES_PER_SOURCE_BYTE
export const WORKTREE_VIEW_STATE_IDENTITY_HEADROOM_BYTES = 64
export const WORKTREE_VIEW_STATE_ENCODING_VERSION_BYTES = 1
export const WORKTREE_VIEW_STATE_PERSISTED_TIMESTAMP_BYTES = 8
export const WORKTREE_VIEW_STATE_FRAMING_BYTES = WORKTREE_VIEW_STATE_ENCODING_VERSION_BYTES + WORKTREE_VIEW_STATE_PERSISTED_TIMESTAMP_BYTES
export const WORKTREE_VIEW_SEARCH_MAX_LENGTH = 40 * 1024
export const WORKTREE_VIEW_STATE_METADATA_RESERVE_BYTES = 8 * 1024
export const WORKTREE_VIEW_STATE_OTHER_FIELDS_RESERVE_BYTES = WORKTREE_VIEW_SEARCH_MAX_LENGTH + WORKTREE_VIEW_STATE_METADATA_RESERVE_BYTES
export const EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES = WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES - WORKTREE_VIEW_STATE_OTHER_FIELDS_RESERVE_BYTES
export const EXPLORER_EXPANSION_MAX_KEYS = 4096
export const EXPLORER_EXPANSION_MAX_KEY_BYTES = 1024
