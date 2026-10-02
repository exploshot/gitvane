import { refTone } from '@/composables/useRefTone'
import { GRAPH_REF_MENU_GEOMETRY, GRAPH_REF_MENU_ROW_HEIGHT_PX } from '@/constants/graphRefMenu'
import type { RefTone } from '@/constants/repositoryView'
import type { BranchRef, RefKind } from '@/types/generated/bindings'

export interface GraphRefWorktree {
  path: string
  branchName: string | null
}

export type GraphRefAction = 'switch' | 'openWorktree' | 'none'

export interface GraphRefEntry {
  fullName: string
  name: string
  kind: RefKind
  tone: RefTone
  isCurrent: boolean
  worktreePath: string | null
  action: GraphRefAction
}

export interface GraphRefRequest {
  repositoryKey: string | null
  contextKey: string | null
  sha: string
  fullName: string
  worktreePath: string | null
}

export interface GraphRefAnchor {
  left: number
  top: number
  bottom: number
  width: number
}

export interface GraphRefViewport {
  width: number
  height: number
}

export interface GraphRefPlacement {
  left: number
  top: number
  width: number
  maxHeight: number
  flipped: boolean
}

function occupiedWorktreePath(
  branch: BranchRef,
  worktrees: readonly GraphRefWorktree[],
  repositoryKey: string | null,
): string | null {
  if (branch.kind !== 'localBranch') return null
  return worktrees.find((tree) => tree.branchName === branch.name
    && (branch.isHead || tree.path !== repositoryKey))?.path ?? null
}

export function graphRefEntries(
  refs: readonly BranchRef[],
  sha: string,
  worktrees: readonly GraphRefWorktree[],
  repositoryKey: string | null,
): GraphRefEntry[] {
  return refs.filter((branch) => branch.targetSha === sha).map((branch) => {
    const isCurrent = branch.kind === 'localBranch' && branch.isHead
    const worktreePath = occupiedWorktreePath(branch, worktrees, repositoryKey)
    const action: GraphRefAction = isCurrent ? 'none'
      : worktreePath !== null ? 'openWorktree'
        : branch.kind === 'localBranch' ? 'switch' : 'none'
    return {
      fullName: branch.fullName,
      name: branch.name,
      kind: branch.kind,
      tone: refTone(branch),
      isCurrent,
      worktreePath,
      action,
    }
  })
}

export function graphRefIdentity(
  repositoryKey: string | null,
  sha: string,
  refs: readonly BranchRef[],
): string {
  return JSON.stringify([repositoryKey, sha, refs.map((branch) => [branch.fullName, branch.name, branch.kind, branch.targetSha, branch.isHead])])
}

export function resolveGraphRefEntry(
  request: GraphRefRequest,
  refs: readonly BranchRef[],
  worktrees: readonly GraphRefWorktree[],
): GraphRefEntry | null {
  const entry = graphRefEntries(refs, request.sha, worktrees, request.repositoryKey)
    .find((item) => item.fullName === request.fullName)
  if (entry === undefined || entry.worktreePath !== request.worktreePath) return null
  return entry
}

export function graphRefMenuPlacement(
  anchor: GraphRefAnchor,
  viewport: GraphRefViewport,
  count: number,
): GraphRefPlacement {
  const { width: preferred, margin, gap, chromeHeight, maximumHeight } = GRAPH_REF_MENU_GEOMETRY
  const width = Math.max(0, Math.min(preferred, viewport.width - margin * 2))
  const left = Math.max(margin, Math.min(anchor.left, viewport.width - width - margin))
  const desired = Math.min(maximumHeight, count * GRAPH_REF_MENU_ROW_HEIGHT_PX + chromeHeight)
  const below = viewport.height - anchor.bottom - gap - margin
  const above = anchor.top - gap - margin
  const flipped = below < desired && above > below
  const maxHeight = Math.max(0, Math.min(desired, flipped ? above : below))
  const top = flipped ? Math.max(margin, anchor.top - gap - maxHeight) : anchor.bottom + gap
  return { left, top, width, maxHeight, flipped }
}
