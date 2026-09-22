import { computed, ref } from 'vue'
import type { ComputedRef } from 'vue'

import { REVIEW_FILE_TREE_PATH_SEPARATOR as SEPARATOR } from '@/constants/reviewFileTree'

export type ReviewFileTreeRowKind = 'directory' | 'file'

const ROW_ID_KIND_SEPARATOR = ':'

export function reviewFileTreeRowId(kind: ReviewFileTreeRowKind, path: string): string {
  return `${kind}${ROW_ID_KIND_SEPARATOR}${path}`
}

export interface ReviewFileTreeRow {
  id: string
  path: string
  name: string
  depth: number
  kind: ReviewFileTreeRowKind
  fileIndex: number | null
  fileCount: number
}

export interface ReviewFileTree {
  rows: ComputedRef<readonly ReviewFileTreeRow[]>
  fileRows: ComputedRef<readonly ReviewFileTreeRow[]>
  isCollapsed: (directoryRowId: string) => boolean
  toggleDirectory: (directoryRowId: string) => void
  rowIndexOfFile: (fileIndex: number) => number
}

interface FileDraft {
  path: string
  name: string
  fileIndex: number
}

interface DirectoryDraft {
  path: string
  name: string
  directories: Map<string, DirectoryDraft>
  files: FileDraft[]
  fileCount: number
}

function createDirectory(path: string, name: string): DirectoryDraft {
  return { path, name, directories: new Map(), files: [], fileCount: 0 }
}

function insertPath(root: DirectoryDraft, path: string, fileIndex: number): void {
  const segments = path.split(SEPARATOR).filter((segment) => segment.length > 0)
  const name = segments.pop()
  if (name === undefined) return
  root.fileCount += 1
  let node = root
  let prefix = ''
  for (const segment of segments) {
    prefix = prefix === '' ? segment : `${prefix}${SEPARATOR}${segment}`
    const existing = node.directories.get(segment)
    const next = existing ?? createDirectory(prefix, segment)
    if (existing === undefined) node.directories.set(segment, next)
    next.fileCount += 1
    node = next
  }
  node.files.push({ path, name, fileIndex })
}

function soleSubdirectoryOf(directory: DirectoryDraft): DirectoryDraft | null {
  if (directory.files.length > 0 || directory.directories.size !== 1) return null
  for (const child of directory.directories.values()) return child
  return null
}

function collapseChain(directory: DirectoryDraft): DirectoryDraft {
  let current = directory
  let child = soleSubdirectoryOf(current)
  while (child !== null) {
    current = { ...child, name: `${current.name}${SEPARATOR}${child.name}` }
    child = soleSubdirectoryOf(current)
  }
  return current
}

function byName(left: { name: string }, right: { name: string }): number {
  return left.name.localeCompare(right.name)
}

function appendRows(
  directory: DirectoryDraft,
  depth: number,
  collapsedDirectoryRowIds: ReadonlySet<string>,
  rows: ReviewFileTreeRow[],
): void {
  const children = [...directory.directories.values()].map(collapseChain).sort(byName)
  for (const child of children) {
    const id = reviewFileTreeRowId('directory', child.path)
    rows.push({ id, path: child.path, name: child.name, depth, kind: 'directory', fileIndex: null, fileCount: child.fileCount })
    if (collapsedDirectoryRowIds.has(id)) continue
    appendRows(child, depth + 1, collapsedDirectoryRowIds, rows)
  }
  for (const file of [...directory.files].sort(byName)) {
    rows.push({
      id: reviewFileTreeRowId('file', file.path), path: file.path, name: file.name,
      depth, kind: 'file', fileIndex: file.fileIndex, fileCount: 1,
    })
  }
}

export function buildReviewFileTreeRows(
  paths: readonly string[],
  collapsedDirectoryRowIds: ReadonlySet<string>,
): readonly ReviewFileTreeRow[] {
  const root = createDirectory('', '')
  paths.forEach((path, fileIndex) => insertPath(root, path, fileIndex))
  const rows: ReviewFileTreeRow[] = []
  appendRows(root, 0, collapsedDirectoryRowIds, rows)
  return rows
}

export function useReviewFileTree(paths: ComputedRef<readonly string[]>): ReviewFileTree {
  const collapsedDirectoryRowIds = ref<ReadonlySet<string>>(new Set())
  const rows = computed(() => buildReviewFileTreeRows(paths.value, collapsedDirectoryRowIds.value))
  const fileRows = computed(() => rows.value.filter((row) => row.kind === 'file'))

  function isCollapsed(directoryRowId: string): boolean {
    return collapsedDirectoryRowIds.value.has(directoryRowId)
  }

  function toggleDirectory(directoryRowId: string): void {
    const next = new Set(collapsedDirectoryRowIds.value)
    if (!next.delete(directoryRowId)) next.add(directoryRowId)
    collapsedDirectoryRowIds.value = next
  }

  function rowIndexOfFile(fileIndex: number): number {
    return rows.value.findIndex((row) => row.fileIndex === fileIndex)
  }

  return { rows, fileRows, isCollapsed, toggleDirectory, rowIndexOfFile }
}
