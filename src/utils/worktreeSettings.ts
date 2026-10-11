import { WORKTREE_BRANCH_PATH_SEPARATOR, WORKTREE_PATH_SEPARATOR, WORKTREE_TEMPLATE_BRANCH, WORKTREE_TEMPLATE_REPO } from '@/constants/worktrees'
import type { AppSettings } from '@/types/generated/bindings'

export function worktreeDefaults(name: string, repoPath: string, settings: NonNullable<AppSettings['worktrees']>): { path: string; branch: string } {
  const repo = repoPath.split(WORKTREE_PATH_SEPARATOR).filter(Boolean).at(-1) ?? ''
  const branch = `${settings.branchPrefix}${name}`
  const parent = settings.defaultParentTemplate
    .replaceAll(WORKTREE_TEMPLATE_REPO, repo)
    .replaceAll(WORKTREE_TEMPLATE_BRANCH, branch.replace(WORKTREE_BRANCH_PATH_SEPARATOR, '-'))
  return { path: name === '' ? '' : parent === '' ? name : `${parent.replace(/\/$/, '')}/${name}`, branch }
}
