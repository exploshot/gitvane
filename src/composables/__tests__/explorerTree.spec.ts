import { describe, expect, it } from 'vitest'

import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import {
  assembleExplorerTree, explorerFolderKey, explorerRemoteKey, explorerSectionKey, explorerStickySection,
  explorerTreeItemPositions, explorerTreeKeyTarget, matchesExplorerQuery, refTreeRows, remoteTreeRows,
} from '@/composables/explorerTree'
import type { ExplorerExpansion, ExplorerTreeRow, ExplorerTreeSection, RefTreeOptions } from '@/composables/explorerTree'
import { EXPLORER_REF_ROW_HEIGHT_PX } from '@/constants/explorer'
import type { BranchRef } from '@/types/generated/bindings'

const SHA = 'a'.repeat(40)
const ROW = EXPLORER_REF_ROW_HEIGHT_PX
const VERIFY_NAMES = ['am2', 'gate44', 'gate45', 'gate46', 'gate47', 'qa5c']

function local(name: string, isHead = false): BranchRef {
  return { ...makeBranch(name, SHA), isHead }
}
function remote(name: string): BranchRef {
  return makeBranch(name, SHA, 'remoteBranch')
}
function options(overrides: Partial<RefTreeOptions> = {}): RefTreeOptions {
  return { scope: 'local', parentKey: 'section:local', depth: 0, strip: '', expansion: {}, forceExpanded: false, ...overrides }
}
function labels(rows: readonly ExplorerTreeRow[]): string[] {
  return rows.map(row => row.kind === 'folder' || row.kind === 'ref' ? `${row.depth}:${row.label}` : `${row.depth}:${row.kind}`)
}
function refPopulation(rows: readonly ExplorerTreeRow[]): number {
  return rows.reduce((total, row) => total + (row.kind === 'ref' && row.depth === 0 ? 1 : row.kind === 'folder' && row.depth === 0 ? row.count : 0), 0)
}
function section(id: ExplorerTreeSection['id'], count: number | null, body: ExplorerTreeRow[] = []): ExplorerTreeSection {
  return { id, count, defaultExpanded: count !== 0, body: () => body }
}

describe('refTreeRows folder grouping', () => {
  const branches = [local('phase3', true), local('codex/dashboard'), local('codex/graph'), local('main')]

  it('folds names by path segment into one collapsed folder at its first position', () => {
    const rows = refTreeRows(branches, options())
    expect(refPopulation(rows)).toBe(branches.length)
    expect(labels(rows)).toEqual(['0:phase3', '0:codex/', '0:main'])
    const folder = rows[1]
    expect(folder?.kind === 'folder' && folder.count).toBe(2)
    expect(folder?.kind === 'folder' && folder.expanded).toBe(false)
  })

  it('counts every ref once across the rendered leaves and folder totals', () => {
    const expanded: ExplorerExpansion = { [explorerFolderKey('local', 'codex/')]: true }
    const rows = refTreeRows(branches, options({ expansion: expanded }))
    const leaves = rows.filter(row => row.kind === 'ref')
    expect(leaves.length).toBeGreaterThan(0)
    expect(leaves).toHaveLength(branches.length)
    expect(labels(rows)).toEqual(['0:phase3', '0:codex/', '1:dashboard', '1:graph', '0:main'])
    expect(rows.filter(row => row.kind === 'ref' && row.depth === 1).every(row => row.parentKey === explorerFolderKey('local', 'codex/'))).toBe(true)
  })

  it('nests deeper segments and opens the folders that hold HEAD', () => {
    const nested = [local('team/alice/fix', true), local('team/bob/feature'), local('team/bob/spike')]
    const rows = refTreeRows(nested, options())
    expect(labels(rows)).toEqual(['0:team/', '1:alice/', '2:fix', '1:bob/'])
    const bob = rows.find(row => row.kind === 'folder' && row.path === 'team/bob/')
    expect(bob?.kind === 'folder' && bob.count).toBe(2)
  })

  it('lets an explicit collapse win over the HEAD default', () => {
    const nested = [local('team/alice/fix', true)]
    const rows = refTreeRows(nested, options({ expansion: { [explorerFolderKey('local', 'team/')]: false } }))
    expect(labels(rows)).toEqual(['0:team/'])
  })

  it('expands every folder while a query is active so matches keep their ancestors', () => {
    const matching = branches.filter(branch => matchesExplorerQuery('graph', branch.name))
    expect(matching.length).toBeGreaterThan(0)
    const rows = refTreeRows(matching, options({ forceExpanded: true }))
    expect(labels(rows)).toEqual(['0:codex/', '1:graph'])
  })

  it('returns no rows for an empty population', () => {
    expect(refTreeRows([], options())).toEqual([])
  })

  it('keeps a branch and a folder of the same name apart', () => {
    const rows = refTreeRows([local('release'), local('release/1.0')], options({ forceExpanded: true }))
    expect(labels(rows)).toEqual(['0:release', '0:release/', '1:1.0'])
    expect(new Set(rows.map(row => row.key)).size).toBe(rows.length)
  })
})

describe('remoteTreeRows', () => {
  const population = [remote('origin/phase3'), ...VERIFY_NAMES.map(name => remote(`origin/verify/${name}`)), remote('origin/codex/sidebar'), remote('origin/main')]
  const remotes = [{ name: 'origin', url: null, branches: population }]

  it('strips the remote prefix and folds origin/verify/* into one folder', () => {
    const rows = remoteTreeRows(remotes, 'section:remotes', {}, false)
    const refs = rows.filter(row => row.kind === 'ref').length
    const folded = rows.reduce((total, row) => total + (row.kind === 'folder' ? row.count : 0), 0)
    expect(refs + folded).toBe(population.length)
    expect(labels(rows)).toEqual(['0:remote', '1:phase3', '1:verify/', '1:codex/', '1:main'])
    const verify = rows.find(row => row.kind === 'folder' && row.label === 'verify/')
    expect(verify?.kind === 'folder' && verify.count).toBe(VERIFY_NAMES.length)
  })

  it('opens the verify folder on request and collapses the whole remote on request', () => {
    const verifyKey = explorerFolderKey(explorerRemoteKey('origin'), 'verify/')
    const open = remoteTreeRows(remotes, 'section:remotes', { [verifyKey]: true }, false)
    expect(open.filter(row => row.parentKey === verifyKey).map(row => row.kind === 'ref' ? row.label : row.kind)).toEqual(VERIFY_NAMES)
    const closed = remoteTreeRows(remotes, 'section:remotes', { [explorerRemoteKey('origin')]: false }, false)
    expect(labels(closed)).toEqual(['0:remote'])
  })
})

describe('assembleExplorerTree', () => {
  const body: ExplorerTreeRow[] = [{ kind: 'note', key: 'n', parentKey: explorerSectionKey('tags'), depth: 0, tone: 'muted', text: 'x', ui: null }]

  it('emits one header per section and hides the body of empty sections unless opened', () => {
    const sections = [section('local', 3, body), section('tags', 0, body), section('stashes', null, body)]
    const rows = assembleExplorerTree(sections, {})
    expect(rows.filter(row => row.kind === 'section')).toHaveLength(sections.length)
    expect(rows.map(row => row.kind)).toEqual(['section', 'note', 'section', 'section', 'note'])
    const opened = assembleExplorerTree(sections, { [explorerSectionKey('tags')]: true, [explorerSectionKey('local')]: false })
    expect(opened.map(row => row.kind)).toEqual(['section', 'section', 'note', 'section', 'note'])
  })
})

describe('explorerStickySection', () => {
  const rows = assembleExplorerTree([
    section('local', 2, [
      { kind: 'ref', key: 'r1', parentKey: 'section:local', depth: 0, branch: local('a'), label: 'a' },
      { kind: 'ref', key: 'r2', parentKey: 'section:local', depth: 0, branch: local('b'), label: 'b' },
    ]),
    section('tags', 0),
  ], {})
  const headers = rows.flatMap((row, index) => row.kind === 'section' ? [index] : [])

  it('shows nothing while every header is still in place', () => {
    expect(headers.length).toBeGreaterThan(0)
    expect(explorerStickySection(rows, headers, 0, ROW)).toBeNull()
  })

  it('pins the passed section and pushes it out as the next header arrives', () => {
    expect(explorerStickySection(rows, headers, ROW / 2, ROW)).toMatchObject({ row: { section: 'local' }, offsetPx: 0 })
    const pushed = explorerStickySection(rows, headers, 2.5 * ROW, ROW)
    expect(pushed?.row.section).toBe('local')
    expect(pushed?.offsetPx).toBe(-ROW / 2)
  })
})

describe('explorerTreeKeyTarget', () => {
  const folderKey = explorerFolderKey('local', 'codex/')
  const rows = assembleExplorerTree([
    section('local', 3, refTreeRows([local('main', true), local('codex/a')], options({ expansion: { [folderKey]: true } }))),
    section('tags', 0),
  ], {})
  const keys = rows.map(row => row.key)

  it('moves across rows and sections, clamping at both ends', () => {
    expect(keys.length).toBeGreaterThan(0)
    expect(explorerTreeKeyTarget(rows, null, 'ArrowDown')).toEqual({ kind: 'focus', key: keys[0] })
    expect(explorerTreeKeyTarget(rows, keys[3]!, 'ArrowDown')).toEqual({ kind: 'focus', key: explorerSectionKey('tags') })
    expect(explorerTreeKeyTarget(rows, explorerSectionKey('tags'), 'ArrowDown')).toEqual({ kind: 'focus', key: explorerSectionKey('tags') })
    expect(explorerTreeKeyTarget(rows, keys[1]!, 'Home')).toEqual({ kind: 'focus', key: keys[0] })
    expect(explorerTreeKeyTarget(rows, keys[1]!, 'End')).toEqual({ kind: 'focus', key: keys[keys.length - 1] })
  })

  it('folds with Left and Right and walks between parent and child', () => {
    expect(explorerTreeKeyTarget(rows, folderKey, 'ArrowLeft')).toEqual({ kind: 'toggle', key: folderKey })
    expect(explorerTreeKeyTarget(rows, folderKey, 'ArrowRight')).toEqual({ kind: 'focus', key: keys[3] })
    expect(explorerTreeKeyTarget(rows, keys[3]!, 'ArrowLeft')).toEqual({ kind: 'focus', key: folderKey })
    expect(explorerTreeKeyTarget(rows, explorerSectionKey('tags'), 'ArrowRight')).toEqual({ kind: 'toggle', key: explorerSectionKey('tags') })
    expect(explorerTreeKeyTarget(rows, keys[1]!, 'ArrowRight')).toBeNull()
  })

  it('ignores other keys and an empty tree', () => {
    expect(explorerTreeKeyTarget(rows, keys[0]!, 'Enter')).toBeNull()
    expect(explorerTreeKeyTarget([], null, 'ArrowDown')).toBeNull()
  })
})

describe('explorerTreeItemPositions', () => {
  it('numbers siblings per parent, levels by depth and skips note rows', () => {
    const folderKey = explorerFolderKey('local', 'codex/')
    const note: ExplorerTreeRow = { kind: 'note', key: 'note', parentKey: explorerSectionKey('tags'), depth: 0, tone: 'muted', text: 'x', ui: null }
    const rows = assembleExplorerTree([
      section('local', 3, refTreeRows([local('main', true), local('codex/a'), local('codex/b')], options({ expansion: { [folderKey]: true } }))),
      section('tags', null, [note]),
    ], {})
    const positions = explorerTreeItemPositions(rows)
    expect(positions.size).toBe(rows.filter(row => row.kind !== 'note').length)
    expect(positions.has('note')).toBe(false)
    expect(positions.get(explorerSectionKey('tags'))).toEqual({ level: 1, setSize: 2, posInSet: 2 })
    expect(positions.get(folderKey)).toEqual({ level: 2, setSize: 2, posInSet: 2 })
    const children = rows.filter(row => row.parentKey === folderKey).map(row => positions.get(row.key))
    expect(children).toEqual([{ level: 3, setSize: 2, posInSet: 1 }, { level: 3, setSize: 2, posInSet: 2 }])
  })
})

describe('matchesExplorerQuery', () => {
  it('matches any value case-insensitively and everything for a blank query', () => {
    expect(matchesExplorerQuery('  ', null)).toBe(true)
    expect(matchesExplorerQuery('Verify', 'origin/verify/am2')).toBe(true)
    expect(matchesExplorerQuery('missing', 'main', null)).toBe(false)
  })
})
