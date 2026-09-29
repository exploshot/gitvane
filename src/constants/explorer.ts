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
  pinned: 'Current branch',
  filter: 'Filter branches and tags',
  noMatches: 'No matching references',
  issues: 'Issues',
  issuesUnavailable: 'Issue connection unavailable',
  issuesDetail: 'Connect an issue provider in repository settings.',
  configure: 'Configure',
  settings: 'Repository settings',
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
  upToDate: 'Up to date',
  ahead: (count: number) => `${count} ahead`,
  behind: (count: number) => `${count} behind`,
  tracking: (upstream: string, ahead: number, behind: number) => `Tracks ${upstream}. ${ahead} ${ahead === 1 ? 'commit' : 'commits'} ahead, ${behind} ${behind === 1 ? 'commit' : 'commits'} behind the last fetched upstream.`,
  branchDescription: (branch: string, tracking: string) => `${branch} · ${tracking}`,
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
export const EXPLORER_LIST_MAX_HEIGHT_PX = 320
