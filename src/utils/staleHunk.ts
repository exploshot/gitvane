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
  | { kind: 'busy'; error: IpcError }

function changedIndices(hunk: DiffHunk): number[] {
  return hunk.lines.flatMap((line, index) => line.origin === 'context' ? [] : [index])
}

function lineKey(line: DiffLine): string {
  return JSON.stringify([line.origin, line.content, line.rawContent])
}

function oldAnchor(hunk: DiffHunk, index: number): number {
  for (let candidate = index; candidate >= 0; candidate -= 1) {
    const line = hunk.lines[candidate]
    if (line !== undefined && line.oldLineno !== null) return line.oldLineno
  }
  return hunk.oldStart - 1
}

function changedKeys(hunk: DiffHunk): string[] {
  return changedIndices(hunk).map(index => anchoredKey(hunk, index))
}

function anchoredKey(hunk: DiffHunk, index: number): string {
  return JSON.stringify([oldAnchor(hunk, index), lineKey(hunk.lines[index]!)])
}

function changeBlockKeys(hunk: DiffHunk, index: number): string[] {
  let start = index
  let end = index + 1
  while (start > 0 && hunk.lines[start - 1]!.origin !== 'context') start -= 1
  while (end < hunk.lines.length && hunk.lines[end]!.origin !== 'context') end += 1
  return hunk.lines.slice(start, end).map((_, offset) => anchoredKey(hunk, start + offset))
}

function sameKeys(left: string[], right: string[]): boolean {
  return left.length === right.length && left.every((key, index) => key === right[index])
}

type LineRemap = { kind: 'matched'; lineIndices: number[] } | { kind: 'missing' } | { kind: 'ambiguous' }

function remapLines(lines: HunkLineSelection, previous: DiffHunk, next: DiffHunk): LineRemap {
  if (previous.oldStart !== next.oldStart) return { kind: 'missing' }
  if (lines.kind === 'wholeHunk') return sameKeys(changedKeys(previous), changedKeys(next))
    ? { kind: 'matched', lineIndices: [] } : { kind: 'missing' }
  const nextIndices = changedIndices(next)
  const previousIndices = changedIndices(previous)
  const lineIndices: number[] = []
  for (const index of lines.lineIndices) {
    const selected = previous.lines[index]
    if (selected === undefined || selected.origin === 'context') return { kind: 'missing' }
    const key = lineKey(selected)
    const anchor = oldAnchor(previous, index)
    const originalMatches = previousIndices.filter(candidate =>
      lineKey(previous.lines[candidate]!) === key && oldAnchor(previous, candidate) === anchor)
    const refreshedMatches = nextIndices.filter(candidate =>
      lineKey(next.lines[candidate]!) === key && oldAnchor(next, candidate) === anchor)
    if (refreshedMatches.length === 0) return { kind: 'missing' }
    if (originalMatches.length !== 1 || refreshedMatches.length !== 1) return { kind: 'ambiguous' }
    const nextIndex = refreshedMatches[0]
    if (nextIndex === undefined) return { kind: 'missing' }
    if (!sameKeys(changeBlockKeys(previous, index), changeBlockKeys(next, nextIndex))) return { kind: 'missing' }
    lineIndices.push(nextIndex)
  }
  return new Set(lineIndices).size === lineIndices.length
    ? { kind: 'matched', lineIndices } : { kind: 'ambiguous' }
}

function fileMatches(file: DiffFile, path: string): boolean {
  return !file.binary && (file.newPath ?? file.oldPath) === path
}

export function resolveRefreshedHunk(files: readonly DiffFile[], source: StaleHunkSource): RefreshedHunk {
  const file = files.find(candidate => fileMatches(candidate, source.path))
  if (file === undefined) return { kind: 'unresolved', reason: STALE_HUNK_REASON.fileGone }
  const remapped = file.hunks.map(hunk => ({ hunk, result: remapLines(source.selection.lines, source.hunk, hunk) }))
  const candidates = remapped.flatMap(({ hunk, result }) => result.kind === 'matched'
    ? [{ hunk, lineIndices: result.lineIndices }] : [])
  if (remapped.some(({ result }) => result.kind === 'ambiguous') || candidates.length > 1) {
    return { kind: 'unresolved', reason: STALE_HUNK_REASON.ambiguous }
  }
  if (candidates.length === 0) return { kind: 'unresolved', reason: STALE_HUNK_REASON.hunkChanged }
  const matched = candidates[0]!
  if (matched.hunk.selection === null) return { kind: 'unresolved', reason: STALE_HUNK_REASON.unselectable }
  const lines: HunkLineSelection = source.selection.lines.kind === 'wholeHunk' ? { kind: 'wholeHunk' }
    : { kind: 'lines', lineIndices: matched.lineIndices }
  return { kind: 'resolved', selection: { id: matched.hunk.selection.id, lines } }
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
  if (refreshed.kind === 'busy') return { status: 'error', error: refreshed.error }
  if (refreshed.kind === 'unresolved') return staleFailure(source, refreshed.reason)
  const second = await apply(refreshed.selection)
  return isStale(second) ? staleFailure(source, STALE_HUNK_REASON.persistent) : second
}
