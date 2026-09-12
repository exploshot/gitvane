import type { CommitNode } from '@/types/generated/bindings'

export interface CommitGraphEdge {
  parentSha: string
  parentLane: number
  parentRow: number
}

export interface CommitGraphRow {
  sha: string
  row: number
  lane: number
  edges: CommitGraphEdge[]
  worktree?: boolean
}

export function computeCommitGraphLayout(commits: readonly CommitNode[], pinnedSha: string | null = null): CommitGraphRow[] {
  const rowBySha = new Map<string, number>()
  const laneBySha = new Map<string, number>()
  const laneOccupants: Array<string | null> = []
  const rows: CommitGraphRow[] = []
  const windowShas = new Set(commits.map((commit) => commit.sha))
  if (pinnedSha !== null && windowShas.has(pinnedSha)) laneOccupants.push(pinnedSha)

  commits.forEach((commit, row) => {
    rowBySha.set(commit.sha, row)

    let lane = laneOccupants.findIndex((occupant) => occupant === commit.sha)
    if (lane === -1) {
      lane = laneOccupants.findIndex((occupant) => occupant === null)
    }
    if (lane === -1) {
      lane = laneOccupants.length
      laneOccupants.push(null)
    }

    for (let i = 0; i < laneOccupants.length; i += 1) {
      if (laneOccupants[i] === commit.sha) {
        laneOccupants[i] = null
      }
    }

    laneBySha.set(commit.sha, lane)

    commit.parents.forEach((parentSha, parentIndex) => {
      if (!windowShas.has(parentSha)) return
      if (parentIndex === 0) {
        laneOccupants[lane] = parentSha
        return
      }
      if (laneOccupants.includes(parentSha)) return
      const freeLane = laneOccupants.findIndex((occupant) => occupant === null)
      if (freeLane === -1) {
        laneOccupants.push(parentSha)
      } else {
        laneOccupants[freeLane] = parentSha
      }
    })

    rows.push({ sha: commit.sha, row, lane, edges: [] })
  })

  rows.forEach((graphRow, index) => {
    const commit = commits[index]
    commit.parents.forEach((parentSha) => {
      const parentRow = rowBySha.get(parentSha)
      const parentLane = laneBySha.get(parentSha)
      if (parentRow === undefined || parentLane === undefined) return
      graphRow.edges.push({ parentSha, parentLane, parentRow })
    })
  })

  return rows
}

export function countCommitGraphLanes(rows: readonly CommitGraphRow[]): number {
  return rows.reduce((max, row) => Math.max(max, row.lane + 1), 0)
}
