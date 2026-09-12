import type { GraphWorktree } from '@/composables/useGraphWorktrees'

/** One or more worktrees sharing a HEAD, anchored at that commit's index. */
export interface WorktreeRowGroup {
  commitPosition: number
  worktrees: readonly GraphWorktree[]
}

export type IndexedRowLookup =
  | { kind: 'worktree'; worktree: GraphWorktree; group: WorktreeRowGroup }
  | { kind: 'commit'; commitIndex: number }

export interface IndexedRowMapping {
  groups: readonly WorktreeRowGroup[]
  extraRows: number
  toDisplayRow(commitIndex: number): number
  worktreeRow(groupIndex: number, offset: number): number
  fromDisplayRow(displayRow: number): IndexedRowLookup
}

function lastIndexAtMost(values: readonly number[], limit: number): number {
  let low = 0
  let high = values.length - 1
  let result = -1
  while (low <= high) {
    const mid = (low + high) >> 1
    if (values[mid] <= limit) { result = mid; low = mid + 1 } else high = mid - 1
  }
  return result
}

/**
 * Maps commit indices <-> display rows when worktree WIP rows are inserted
 * immediately before their HEAD commit's row, grouped by shared HEAD.
 */
export function buildIndexedRowMapping(groups: readonly WorktreeRowGroup[]): IndexedRowMapping {
  const sorted = [...groups].sort((a, b) => a.commitPosition - b.commitPosition)
  const commitPositions = sorted.map(group => group.commitPosition)
  const cumulativeExtra: number[] = []
  const blockStart: number[] = []
  let running = 0
  sorted.forEach((group, index) => {
    const before = index === 0 ? 0 : cumulativeExtra[index - 1]
    blockStart.push(group.commitPosition + before)
    running += group.worktrees.length
    cumulativeExtra.push(running)
  })

  function toDisplayRow(commitIndex: number): number {
    const k = lastIndexAtMost(commitPositions, commitIndex)
    return commitIndex + (k < 0 ? 0 : cumulativeExtra[k])
  }
  function worktreeRow(groupIndex: number, offset: number): number {
    return blockStart[groupIndex] + offset
  }
  function fromDisplayRow(displayRow: number): IndexedRowLookup {
    const i = lastIndexAtMost(blockStart, displayRow)
    if (i >= 0 && displayRow < blockStart[i] + sorted[i].worktrees.length) {
      return { kind: 'worktree', worktree: sorted[i].worktrees[displayRow - blockStart[i]], group: sorted[i] }
    }
    return { kind: 'commit', commitIndex: displayRow - (i < 0 ? 0 : cumulativeExtra[i]) }
  }
  return { groups: sorted, extraRows: running, toDisplayRow, worktreeRow, fromDisplayRow }
}
