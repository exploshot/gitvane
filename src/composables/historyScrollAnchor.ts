import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import type { CommitNode } from '@/types/generated/bindings'

export interface HistoryScrollAnchor { sha: string; offset: number }
interface HistoryScrollSurface {
  capture: (scrollTop: number) => HistoryScrollAnchor | null
  restore: (anchor: HistoryScrollAnchor | null) => number | null
}
const surfaces = new WeakMap<HTMLElement, HistoryScrollSurface>()

export function registerHistoryScrollSurface(element: HTMLElement, surface: HistoryScrollSurface): () => void {
  surfaces.set(element, surface)
  return () => surfaces.delete(element)
}

export function historyScrollSurface(element: HTMLElement): HistoryScrollSurface | undefined {
  return surfaces.get(element)
}

export function captureHistoryScrollAnchor(commits: readonly CommitNode[], scrollTop: number): HistoryScrollAnchor | null {
  const top = Math.round(scrollTop)
  if (top < COMMIT_ROW_HEIGHT_PX) return null
  const index = Math.floor(top / COMMIT_ROW_HEIGHT_PX)
  const commit = commits[index]
  return commit === undefined ? null : { sha: commit.sha, offset: top - index * COMMIT_ROW_HEIGHT_PX }
}

export function historyScrollTop(commits: readonly CommitNode[], anchor: HistoryScrollAnchor | null): number {
  if (anchor === null) return 0
  const index = commits.findIndex(commit => commit.sha === anchor.sha)
  return index < 0 ? 0 : index * COMMIT_ROW_HEIGHT_PX + anchor.offset
}
