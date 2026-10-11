import { REPOSITORY_SURFACES } from '@/constants/repositoryView'
import { INSIGHTS_COPY } from '@/constants/repositoryInsights'
import type { RepositorySurface } from '@/constants/repositoryView'
import type { IconName } from '@/constants/shell'
import { pluralize } from '@/utils/pluralize'

function surfaceEntry(id: RepositorySurface): typeof REPOSITORY_SURFACES[number] {
  const surface = REPOSITORY_SURFACES.find(entry => entry.id === id)
  if (surface === undefined) throw new Error(`Unknown repository surface ${id}`)
  return surface
}

function surfaceTitle(id: RepositorySurface): string {
  return surfaceEntry(id).label
}

function surfaceIcon(id: RepositorySurface): IconName {
  return surfaceEntry(id).icon
}

export interface RepositoryViewTab {
  id: RepositorySurface
  label: string
  title: string
  icon: IconName
}

export const REPOSITORY_VIEW_TABS: readonly RepositoryViewTab[] = [
  { id: 'graph', label: 'History', title: surfaceTitle('graph'), icon: surfaceIcon('graph') },
  { id: 'insights', label: INSIGHTS_COPY.tab, title: surfaceTitle('insights'), icon: surfaceIcon('insights') },
  { id: 'pullRequests', label: 'PRs', title: surfaceTitle('pullRequests'), icon: surfaceIcon('pullRequests') },
  { id: 'stacks', label: 'Stacks', title: surfaceTitle('stacks'), icon: surfaceIcon('stacks') },
  { id: 'branchHealth', label: 'Branches', title: surfaceTitle('branchHealth'), icon: surfaceIcon('branchHealth') },
  { id: 'issues', label: 'Issues', title: surfaceTitle('issues'), icon: surfaceIcon('issues') },
]

export const CONFLICTS_VIEW_TAB: RepositoryViewTab = { id: 'conflicts', label: 'Conflicts', title: surfaceTitle('conflicts'), icon: surfaceIcon('conflicts') }
export const COMPARE_VIEW_TAB: RepositoryViewTab = { id: 'compare', label: 'Compare', title: surfaceTitle('compare'), icon: surfaceIcon('compare') }
export const REBASE_MODE_SURFACE: RepositorySurface = 'rebase'
export const REBASE_MODE_ICON: IconName = surfaceIcon(REBASE_MODE_SURFACE)
export const REPOSITORY_HEADER_COMPACT_BELOW_PX = 1400

export const REPOSITORY_HEADER_COPY = {
  views: 'Repository views',
  branchMenu: 'Branch actions',
  newBranch: 'New branch…',
  rebaseInteractive: 'Rebase interactively…',
  compareWithCurrent: 'Compare with current…',
  deleteBranch: 'Delete branch…',
  overflow: 'Repository actions',
  remotes: (count: number) => pluralize(count, 'remote'),
  remotesMenu: 'Configured remotes',
  compareSelected: 'Compare',
  compareSelectedTitle: 'Compare the two selected commits',
  compareRangeTitle: 'Compare the selected range endpoints',
  rebaseMode: 'Interactive rebase',
  rebaseSummary: (count: number, upstream: string) => `${pluralize(count, 'commit')} onto ${upstream}`,
  rebaseDraft: 'Prepare a plan to apply',
  apply: 'Apply',
  cancel: 'Cancel',
  replaceDraft: (upstream: string) => `Replace the draft with a plan onto ${upstream}?`,
  keepDraft: 'Keep draft',
  replace: 'Replace',
  rebasing: (source: string, target: string) => `Rebasing ${source} onto ${target}`,
  merging: (source: string, target: string) => `Merging ${source} into ${target}`,
  interactiveRebase: (head: string, upstream: string) => `Interactive rebase of ${head} onto ${upstream} stopped`,
  workingTree: 'Unmerged paths in the working tree',
  conflictCount: (count: number) => pluralize(count, 'conflict'),
  conflictsPending: 'conflicts need resolution',
  resolve: 'Resolve',
  continue: 'Continue',
  abort: 'Abort',
  resolveFirst: 'Resolve all conflicts first',
} as const
