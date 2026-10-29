import { STALE_HUNK_ERROR_CODE, STALE_HUNK_REASON, STALE_HUNK_COPY } from '@/constants/staging'
import type { StaleHunkReason } from '@/constants/staging'
import type { DiffFile, DiffHunk, DiffLine, HunkLineSelection, HunkSelection, IpcError, Result } from '@/types/generated/bindings'

export interface StaleHunkSource {
  path: string
  hunk: DiffHunk
  selection: HunkSelection
}

export type RefreshedHunk =
  | { kind: 'resolved'; selection: HunkSelection }
  | { kind: 'unresolved'; reason: StaleHunkReason }

function changedIndices(hunk: DiffHunk): number[] {
  return hunk.lines.flatMap((line, index) => line.origin === 'context' ? [] : [index])
}

function lineKey(line: DiffLine): string {
  return JSON.stringify([line.origin, line.content])
}

function changedKeys(hunk: DiffHunk): string[] {
  return changedIndices(hunk).map(index => lineKey(hunk.lines[index]!))
}

function sameKeys(left: string[], right: string[]): boolean {
  return left.length === right.length && left.every((key, index) => key === right[index])
}

function remapLines(lines: HunkLineSelection, previous: DiffHunk, next: DiffHunk): HunkLineSelection {
  if (lines.kind === 'wholeHunk') return { kind: 'wholeHunk' }
  const before = changedIndices(previous)
  const after = changedIndices(next)
  return { kind: 'lines', lineIndices: lines.lineIndices.map(index => after[before.indexOf(index)]!) }
}

function fileMatches(file: DiffFile, path: string): boolean {
  return !file.binary && (file.newPath ?? file.oldPath) === path
}

export function resolveRefreshedHunk(files: readonly DiffFile[], source: StaleHunkSource): RefreshedHunk {
  const file = files.find(candidate => fileMatches(candidate, source.path))
  if (file === undefined) return { kind: 'unresolved', reason: STALE_HUNK_REASON.fileGone }
  const wanted = changedKeys(source.hunk)
  const candidates = file.hunks.filter(hunk => sameKeys(changedKeys(hunk), wanted))
  if (candidates.length === 0) return { kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged }
  if (candidates.length > 1) return { kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous }
  const matched = candidates[0]!
  if (matched.selection === null) return { kind: 'unresolved', reason: STALE_HUNK_REASON.unselectable }
  return { kind: 'resolved', selection: { id: matched.selection.id, lines: remapLines(source.selection.lines, source.hunk, matched) } }
}

function isStale(result: Result<unknown, IpcError>): boolean {
  return result.status === 'error' && result.error.code === STALE_HUNK_ERROR_CODE
}

function staleFailure(source: StaleHunkSource, reason: StaleHunkReason): Result<unknown, IpcError> {
  return { status: 'error', error: { code: STALE_HUNK_ERROR_CODE, message: STALE_HUNK_COPY[reason](source.path) } }
}

export async function applyWithStaleRefresh(
  source: StaleHunkSource,
  apply: (selection: HunkSelection) => Promise<Result<unknown, IpcError>>,
  refresh: () => Promise<RefreshedHunk>,
): Promise<Result<unknown, IpcError>> {
  const first = await apply(source.selection)
  if (!isStale(first)) return first
  const refreshed = await refresh()
  if (refreshed.kind === 'unresolved') return staleFailure(source, refreshed.reason)
  const second = await apply(refreshed.selection)
  return isStale(second) ? staleFailure(source, STALE_HUNK_REASON.persistent) : second
}
