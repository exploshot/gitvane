import { REPOSITORY_SURFACES } from '@/constants/repositoryView'
import type { RepositorySurface } from '@/constants/repositoryView'
import { pluralize } from '@/utils/pluralize'

function surfaceTitle(id: RepositorySurface): string {
  const surface = REPOSITORY_SURFACES.find(entry => entry.id === id)
  if (surface === undefined) throw new Error(`Unknown repository surface ${id}`)
  return surface.label
}

export interface RepositoryViewTab {
  id: RepositorySurface
  label: string
  title: string
}

export const REPOSITORY_VIEW_TABS: readonly RepositoryViewTab[] = [
  { id: 'graph', label: 'History', title: surfaceTitle('graph') },
  { id: 'pullRequests', label: 'PRs', title: surfaceTitle('pullRequests') },
  { id: 'stacks', label: 'Stacks', title: surfaceTitle('stacks') },
  { id: 'branchHealth', label: 'Branches', title: surfaceTitle('branchHealth') },
  { id: 'issues', label: 'Issues', title: surfaceTitle('issues') },
]

export const CONFLICTS_VIEW_TAB: RepositoryViewTab = { id: 'conflicts', label: 'Conflicts', title: surfaceTitle('conflicts') }
export const COMPARE_VIEW_TAB: RepositoryViewTab = { id: 'compare', label: 'Compare', title: surfaceTitle('compare') }
export const REBASE_MODE_SURFACE: RepositorySurface = 'rebase'
export const REPOSITORY_HEADER_COMPACT_BELOW_PX = 1100

export const REPOSITORY_HEADER_COPY = {
  views: 'Repository views',
  branchMenu: 'Branch actions',
  newBranch: 'New branch…',
  rebaseInteractive: 'Rebase interactively…',
  compareWithCurrent: 'Compare with current…',
  deleteBranch: 'Delete branch…',
  overflow: 'Repository actions',
  compareSelected: 'Compare',
  compareSelectedTitle: 'Compare the two selected commits',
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
