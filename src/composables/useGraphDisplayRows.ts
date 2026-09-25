import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import { COMMIT_GRAPH_INVALID_LAYOUT } from '@/constants/graph'
import type { BranchRef, CommitNode, GraphLayoutRow } from '@/types/generated/bindings'

export type GraphRevealTarget = { kind: 'commit'; sha: string } | { kind: 'worktree'; path: string }

export type GraphDisplayRow =
  | { kind: 'commit'; key: string; graph: CommitGraphRow; commit: CommitNode }
  | { kind: 'worktree'; key: string; graph: CommitGraphRow; worktree: GraphWorktree }

export function graphLayoutMatches(commits: readonly CommitNode[], layout: readonly GraphLayoutRow[]): boolean {
  return layout.length === commits.length && layout.every((row, index) => row.sha === commits[index]?.sha)
}

export function graphDisplayRows(
  commits: readonly CommitNode[],
  refsBySha: ReadonlyMap<string, readonly BranchRef[]>,
  worktrees: readonly GraphWorktree[],
  layout: readonly GraphLayoutRow[],
  query = '',
): GraphDisplayRow[] {
  const needle = query.trim().toLocaleLowerCase()
  const matches = (values: readonly string[]) => values.some((value) => value.toLocaleLowerCase().includes(needle))
  if (!graphLayoutMatches(commits, layout)) throw new RangeError(COMMIT_GRAPH_INVALID_LAYOUT)
  const worktreeLaneStart = countCommitGraphLanes(layout)
  const worktreesByHead = new Map<string, GraphWorktree[]>()
  for (const worktree of worktrees) {
    if (worktree.changeCount === 0) continue
    const attached = worktreesByHead.get(worktree.headOid)
    if (attached === undefined) worktreesByHead.set(worktree.headOid, [worktree])
    else attached.push(worktree)
  }
  const rows: GraphDisplayRow[] = []
  const visibleCommitRows = new Map<string, number>()
  commits.forEach((commit, index) => {
    const graph = layout[index]
    if (graph === undefined) throw new RangeError(COMMIT_GRAPH_INVALID_LAYOUT)
    const attached = worktreesByHead.get(commit.sha) ?? []
    const commitMatches = matches([commit.sha, commit.summary, commit.author.name,
      ...(refsBySha.get(commit.sha) ?? []).map((branch) => branch.name)])
    const matchingWorktrees = commitMatches ? attached : attached.filter((worktree) =>
      matches([worktree.path, worktree.branchName ?? '']))
    if (!commitMatches && matchingWorktrees.length === 0) return
    for (const worktree of matchingWorktrees) {
      const key = `worktree:${worktree.path}`
      rows.push({ kind: 'worktree', key, worktree, graph: { sha: key, row: rows.length, lane: worktreeLaneStart + worktrees.indexOf(worktree), edges: [], worktree: true } })
    }
    visibleCommitRows.set(commit.sha, rows.length)
    rows.push({ kind: 'commit', key: commit.sha, commit, graph: { ...graph, row: rows.length } })
  })
  for (const row of rows) {
    if (row.kind === 'worktree') {
      const parentRow = visibleCommitRows.get(row.worktree.headOid)
      if (parentRow !== undefined) row.graph.edges.push({ parentSha: row.worktree.headOid, parentLane: rows[parentRow].graph.lane, parentRow })
      continue
    }
    row.graph.edges = row.graph.edges.flatMap((edge) => {
      const parentRow = visibleCommitRows.get(edge.parentSha)
      return parentRow === undefined ? [] : [{ ...edge, parentRow }]
    })
  }
  return rows
}
