import type { SavedPrViewDto, SavedPrViewOrigin, SavedPrViewRejectionDto } from '@/types/generated/bindings'

interface SavedPrViewEntryIdentity {
  id: string
  name: string
  sortOrder: number
  origin: SavedPrViewOrigin
}

export interface SavedPrViewEvaluableEntry extends SavedPrViewEntryIdentity {
  kind: 'evaluable'
  view: SavedPrViewDto
}

export interface SavedPrViewRejectedEntry extends SavedPrViewEntryIdentity {
  kind: 'rejected'
  rejection: SavedPrViewRejectionDto
}

export type SavedPrViewEntry = SavedPrViewEvaluableEntry | SavedPrViewRejectedEntry

// see NGG-324: a rejected row is owned and orderable, so the two wire arrays
// are one ordered set; a reorder has to name every id in it.
export function mergeSavedPrViewEntries(
  views: readonly SavedPrViewDto[],
  rejected: readonly SavedPrViewRejectionDto[],
): SavedPrViewEntry[] {
  const evaluable: SavedPrViewEntry[] = views.map(view => ({
    kind: 'evaluable',
    id: view.id,
    name: view.name,
    sortOrder: view.sortOrder,
    origin: view.origin,
    view,
  }))
  const refused: SavedPrViewEntry[] = rejected.map(rejection => ({
    kind: 'rejected',
    id: rejection.id,
    name: rejection.name,
    sortOrder: rejection.sortOrder,
    origin: rejection.origin,
    rejection,
  }))
  return [...evaluable, ...refused].sort(
    (left, right) => left.sortOrder - right.sortOrder || left.id.localeCompare(right.id),
  )
}

export function savedPrViewOrderedIds(entries: readonly SavedPrViewEntry[]): string[] {
  return entries.map(entry => entry.id)
}

export function moveSavedPrViewId(
  orderedIds: readonly string[],
  id: string,
  offset: number,
): string[] | null {
  const from = orderedIds.indexOf(id)
  if (from < 0) return null
  const to = from + offset
  if (to < 0 || to >= orderedIds.length) return null
  const next = [...orderedIds]
  next.splice(from, 1)
  next.splice(to, 0, id)
  return next
}
