import { EXPLORER_REF_PATH_SEPARATOR } from '@/constants/explorer'
import type { ExplorerSectionId } from '@/constants/explorer'
import type { ExplorerRemote, ExplorerWorktree } from '@/composables/useExplorer'
import type { BranchRef, StashEntry, SubmoduleEntry, SubtreeEntry } from '@/types/generated/bindings'

export type ExplorerExpansion = Readonly<Record<string, boolean>>
export type ExplorerNoteTone = 'muted' | 'status' | 'failure' | 'alert' | 'warning'
export type ExplorerNoteAction = 'retry-branches' | 'retry-remotes' | 'dismiss-worktree-outcome'

interface ExplorerRowPlacement { key: string; parentKey: string | null; depth: number }

export type ExplorerSectionRow = ExplorerRowPlacement & {
  kind: 'section'; section: ExplorerSectionId; count: number | null; expanded: boolean
}
export type ExplorerFolderRow = ExplorerRowPlacement & {
  kind: 'folder'; path: string; label: string; count: number; expanded: boolean
}
export type ExplorerRemoteRow = ExplorerRowPlacement & {
  kind: 'remote'; name: string; url: string | null; expanded: boolean
}
export type ExplorerNoteRow = ExplorerRowPlacement & { kind: 'note'; tone: ExplorerNoteTone; text: string; ui: string | null }

export interface ExplorerMessage {
  key: string; tone: ExplorerNoteTone; text: string; detail: string | null; ui: string; action: ExplorerNoteAction | null
}

export type ExplorerTreeRow = ExplorerSectionRow | ExplorerFolderRow | ExplorerRemoteRow | ExplorerNoteRow
  | (ExplorerRowPlacement & { kind: 'ref'; branch: BranchRef; label: string })
  | (ExplorerRowPlacement & { kind: 'stash'; entry: StashEntry })
  | (ExplorerRowPlacement & { kind: 'worktree'; tree: ExplorerWorktree })
  | (ExplorerRowPlacement & { kind: 'submodule'; entry: SubmoduleEntry })
  | (ExplorerRowPlacement & { kind: 'subtree'; entry: SubtreeEntry })
  | (ExplorerRowPlacement & { kind: 'host-sibling'; endpoint: string; label: string })

export type ExplorerExpandableRow = ExplorerSectionRow | ExplorerFolderRow | ExplorerRemoteRow

export interface ExplorerTreeSection {
  id: ExplorerSectionId
  count: number | null
  defaultExpanded: boolean
  alwaysVisible?: (sectionKey: string) => ExplorerTreeRow[]
  body: (sectionKey: string) => ExplorerTreeRow[]
}

export interface RefTreeOptions {
  scope: string
  parentKey: string
  depth: number
  strip: string
  expansion: ExplorerExpansion
  forceExpanded: boolean
}

interface RefLeaf { branch: BranchRef; label: string }
interface RefFolder {
  path: string
  segment: string
  count: number
  containsHead: boolean
  folders: Map<string, RefFolder>
  children: (RefFolder | RefLeaf)[]
}

export const explorerSectionKey = (id: ExplorerSectionId): string => `section:${id}`
export const explorerRemoteKey = (name: string): string => `remote:${name}`
export const explorerFolderKey = (scope: string, path: string): string => `${scope}:folder:${path}`
export const explorerRefKey = (branch: BranchRef): string => `ref:${branch.fullName}`

export function isExpandableRow(row: ExplorerTreeRow): row is ExplorerExpandableRow {
  return row.kind === 'section' || row.kind === 'folder' || row.kind === 'remote'
}

function folderNode(path: string, segment: string): RefFolder {
  return { path, segment, count: 0, containsHead: false, folders: new Map(), children: [] }
}

function refTree(branches: readonly BranchRef[], strip: string): RefFolder {
  const root = folderNode('', '')
  for (const branch of branches) {
    const name = branch.name
    const relative = strip.length > 0 && name.startsWith(strip) ? name.slice(strip.length) : name
    const boundary = relative.lastIndexOf(EXPLORER_REF_PATH_SEPARATOR)
    const segments = boundary < 0 ? [] : relative.slice(0, boundary).split(EXPLORER_REF_PATH_SEPARATOR)
    let folder = root
    for (const segment of segments) {
      let child = folder.folders.get(segment)
      if (child === undefined) {
        child = folderNode(`${folder.path}${segment}${EXPLORER_REF_PATH_SEPARATOR}`, segment)
        folder.folders.set(segment, child)
        folder.children.push(child)
      }
      child.count += 1
      if (branch.isHead) child.containsHead = true
      folder = child
    }
    folder.children.push({ branch, label: relative.slice(boundary + 1) })
  }
  return root
}

function flattenRefTree(nodes: readonly (RefFolder | RefLeaf)[], parentKey: string, depth: number, options: RefTreeOptions): ExplorerTreeRow[] {
  return nodes.flatMap((node): ExplorerTreeRow[] => {
    if ('branch' in node) {
      return [{ kind: 'ref', key: explorerRefKey(node.branch), parentKey, depth, branch: node.branch, label: node.label }]
    }
    const key = explorerFolderKey(options.scope, node.path)
    const expanded = options.expansion[key] ?? (options.forceExpanded || node.containsHead)
    const row: ExplorerTreeRow = {
      kind: 'folder', key, parentKey, depth, path: node.path,
      label: `${node.segment}${EXPLORER_REF_PATH_SEPARATOR}`, count: node.count, expanded,
    }
    return expanded ? [row, ...flattenRefTree(node.children, key, depth + 1, options)] : [row]
  })
}

export function refTreeRows(branches: readonly BranchRef[], options: RefTreeOptions): ExplorerTreeRow[] {
  return flattenRefTree(refTree(branches, options.strip).children, options.parentKey, options.depth, options)
}

export function remoteTreeRows(remotes: readonly ExplorerRemote[], parentKey: string, expansion: ExplorerExpansion, forceExpanded: boolean): ExplorerTreeRow[] {
  return remotes.flatMap((remote): ExplorerTreeRow[] => {
    const key = explorerRemoteKey(remote.name)
    const expanded = expansion[key] ?? true
    const row: ExplorerTreeRow = { kind: 'remote', key, parentKey, depth: 0, name: remote.name, url: remote.url, expanded }
    if (!expanded) return [row]
    return [row, ...refTreeRows(remote.branches, {
      scope: key, parentKey: key, depth: 1, strip: `${remote.name}${EXPLORER_REF_PATH_SEPARATOR}`, expansion, forceExpanded,
    })]
  })
}

export function assembleExplorerTree(sections: readonly ExplorerTreeSection[], expansion: ExplorerExpansion): ExplorerTreeRow[] {
  return sections.flatMap((section): ExplorerTreeRow[] => {
    const key = explorerSectionKey(section.id)
    const expanded = expansion[key] ?? section.defaultExpanded
    const header: ExplorerTreeRow = { kind: 'section', key, parentKey: null, depth: 0, section: section.id, count: section.count, expanded }
    const alwaysVisible = section.alwaysVisible?.(key) ?? []
    return expanded ? [header, ...alwaysVisible, ...section.body(key)] : [header, ...alwaysVisible]
  })
}

export interface ExplorerStickySection { row: ExplorerSectionRow; offsetPx: number }

export function explorerStickySection(rows: readonly ExplorerTreeRow[], headerIndices: readonly number[], scrollTopPx: number, rowHeightPx: number): ExplorerStickySection | null {
  const passed = headerIndices.filter(index => index * rowHeightPx < scrollTopPx)
  const current = passed[passed.length - 1]
  if (current === undefined) return null
  const row = rows[current]
  if (row === undefined || row.kind !== 'section') return null
  const next = headerIndices.find(index => index > current)
  const nextTopPx = (next ?? rows.length) * rowHeightPx
  return { row, offsetPx: Math.min(0, nextTopPx - scrollTopPx - rowHeightPx) }
}

export type ExplorerTreeItemAttrs = Readonly<Record<string, string | number | boolean>>

export interface ExplorerTreeItemPosition { level: number; setSize: number; posInSet: number }

export function explorerTreeItemPositions(rows: readonly ExplorerTreeRow[]): Map<string, ExplorerTreeItemPosition> {
  const items = rows.filter(row => row.kind !== 'note')
  const sizes = new Map<string | null, number>()
  for (const row of items) sizes.set(row.parentKey, (sizes.get(row.parentKey) ?? 0) + 1)
  const seen = new Map<string | null, number>()
  const positions = new Map<string, ExplorerTreeItemPosition>()
  for (const row of items) {
    const posInSet = (seen.get(row.parentKey) ?? 0) + 1
    seen.set(row.parentKey, posInSet)
    positions.set(row.key, { level: row.kind === 'section' ? 1 : row.depth + 2, setSize: sizes.get(row.parentKey) ?? posInSet, posInSet })
  }
  return positions
}

export type ExplorerTreeKeyTarget = { kind: 'focus'; key: string } | { kind: 'toggle'; key: string }

export const EXPLORER_TREE_KEYS = ['ArrowDown', 'ArrowUp', 'Home', 'End', 'ArrowLeft', 'ArrowRight'] as const

export function explorerTreeKeyTarget(rows: readonly ExplorerTreeRow[], currentKey: string | null, key: string): ExplorerTreeKeyTarget | null {
  const focusable = rows.filter(row => row.kind !== 'note')
  const first = focusable[0]
  const last = focusable[focusable.length - 1]
  if (first === undefined || last === undefined) return null
  const position = focusable.findIndex(row => row.key === currentKey)
  const current = focusable[position]
  if (key === 'Home') return { kind: 'focus', key: first.key }
  if (key === 'End') return { kind: 'focus', key: last.key }
  if (current === undefined) return key === 'ArrowDown' || key === 'ArrowUp' ? { kind: 'focus', key: first.key } : null
  if (key === 'ArrowDown') return { kind: 'focus', key: (focusable[position + 1] ?? current).key }
  if (key === 'ArrowUp') return { kind: 'focus', key: (focusable[position - 1] ?? current).key }
  if (key === 'ArrowRight') {
    if (!isExpandableRow(current)) return null
    if (!current.expanded) return { kind: 'toggle', key: current.key }
    const child = focusable[position + 1]
    return child !== undefined && child.parentKey === current.key ? { kind: 'focus', key: child.key } : null
  }
  if (key === 'ArrowLeft') {
    if (isExpandableRow(current) && current.expanded) return { kind: 'toggle', key: current.key }
    return current.parentKey === null ? null : { kind: 'focus', key: current.parentKey }
  }
  return null
}

export function matchesExplorerQuery(query: string, ...values: readonly (string | null)[]): boolean {
  const needle = query.trim().toLocaleLowerCase()
  return needle.length === 0 || values.some(value => value !== null && value.toLocaleLowerCase().includes(needle))
}
