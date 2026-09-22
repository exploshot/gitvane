import { computed, ref } from 'vue'
import type { ComputedRef } from 'vue'

import { REVIEW_FILE_TREE_PATH_SEPARATOR as SEPARATOR } from '@/constants/reviewFileTree'

export type ReviewFileTreeRowKind = 'directory' | 'file'

export interface ReviewFileTreeRow {
  id: string
  name: string
  depth: number
  kind: ReviewFileTreeRowKind
  fileIndex: number | null
  fileCount: number
}

export interface ReviewFileTree {
  rows: ComputedRef<readonly ReviewFileTreeRow[]>
  fileRows: ComputedRef<readonly ReviewFileTreeRow[]>
  isCollapsed: (directoryId: string) => boolean
  toggleDirectory: (directoryId: string) => void
  rowIndexOfFile: (fileIndex: number) => number
}

interface FileDraft {
  id: string
  name: string
  fileIndex: number
}

interface DirectoryDraft {
  id: string
  name: string
  directories: Map<string, DirectoryDraft>
  files: FileDraft[]
  fileCount: number
}

function createDirectory(id: string, name: string): DirectoryDraft {
  return { id, name, directories: new Map(), files: [], fileCount: 0 }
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
  node.files.push({ id: path, name, fileIndex })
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
  collapsedDirectoryIds: ReadonlySet<string>,
  rows: ReviewFileTreeRow[],
): void {
  const children = [...directory.directories.values()].map(collapseChain).sort(byName)
  for (const child of children) {
    rows.push({ id: child.id, name: child.name, depth, kind: 'directory', fileIndex: null, fileCount: child.fileCount })
    if (collapsedDirectoryIds.has(child.id)) continue
    appendRows(child, depth + 1, collapsedDirectoryIds, rows)
  }
  for (const file of [...directory.files].sort(byName)) {
    rows.push({ id: file.id, name: file.name, depth, kind: 'file', fileIndex: file.fileIndex, fileCount: 1 })
  }
}

export function buildReviewFileTreeRows(
  paths: readonly string[],
  collapsedDirectoryIds: ReadonlySet<string>,
): readonly ReviewFileTreeRow[] {
  const root = createDirectory('', '')
  paths.forEach((path, fileIndex) => insertPath(root, path, fileIndex))
  const rows: ReviewFileTreeRow[] = []
  appendRows(root, 0, collapsedDirectoryIds, rows)
  return rows
}

export function useReviewFileTree(paths: ComputedRef<readonly string[]>): ReviewFileTree {
  const collapsedDirectoryIds = ref<ReadonlySet<string>>(new Set())
  const rows = computed(() => buildReviewFileTreeRows(paths.value, collapsedDirectoryIds.value))
  const fileRows = computed(() => rows.value.filter((row) => row.kind === 'file'))

  function isCollapsed(directoryId: string): boolean {
    return collapsedDirectoryIds.value.has(directoryId)
  }

  function toggleDirectory(directoryId: string): void {
    const next = new Set(collapsedDirectoryIds.value)
    if (!next.delete(directoryId)) next.add(directoryId)
    collapsedDirectoryIds.value = next
  }

  function rowIndexOfFile(fileIndex: number): number {
    return rows.value.findIndex((row) => row.fileIndex === fileIndex)
  }

  return { rows, fileRows, isCollapsed, toggleDirectory, rowIndexOfFile }
}
