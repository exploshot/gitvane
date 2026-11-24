import { describe, expect, it } from 'vitest'

import {
  conflictCase, conflictError, conflictRow, decodeConflictText, encodeConflictText,
  isMergeConflict, isMergeConflictArray, retainPaths,
} from '@/composables/useConflicts'
import { CONFLICT_CASES } from '@/constants/conflict'
import type { ConflictBlob, MergeConflict } from '@/types/generated/bindings'

const FILE_MODE = 33188
const NUL = 0
const INVALID_UTF8 = 255
const encoder = new TextEncoder()

function blob(oid: string, text: string): ConflictBlob {
  return { oid, mode: FILE_MODE, content: Array.from(encoder.encode(text)) }
}

function rawBlob(oid: string, content: number[]): ConflictBlob {
  return { oid, mode: FILE_MODE, content }
}

const bothModified: MergeConflict = {
  path: 'crates/git-engine/src/lib.rs',
  ancestor: blob('base-1', 'let base = 1;\n'),
  ours: blob('ours-1', 'let ours = 1;\n'),
  theirs: blob('theirs-1', 'let theirs = 1;\n'),
  hunks: [{
    ancestor: Array.from(encoder.encode('let base = 1;\n')),
    ours: Array.from(encoder.encode('let ours = 1;\n')),
    theirs: Array.from(encoder.encode('let theirs = 1;\n')),
    oursStart: 0, oursEnd: 1, theirsStart: 0, theirsEnd: 1, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs',
  }],
  editor: { content: Array.from(encoder.encode('let ours = 1;\n')), hunks: [{ startLine: 0, endLine: 1 }],
    oursProvenance: ['ours'], theirsProvenance: ['theirs'] },
}
const addAdd: MergeConflict = {
  path: 'docs/added.md',
  ancestor: null,
  ours: blob('ours-2', '# ours\n'),
  theirs: blob('theirs-2', '# theirs\n'),
  hunks: [],
  editor: { content: Array.from(encoder.encode('# ours\n')), hunks: [],
    oursProvenance: ['ours'], theirsProvenance: ['theirs'] },
}
const modifyDelete: MergeConflict = {
  path: 'src/kept.ts',
  ancestor: blob('base-3', 'export const kept = 0\n'),
  ours: blob('ours-3', 'export const kept = 1\n'),
  theirs: null,
  hunks: [],
  editor: { content: Array.from(encoder.encode('export const kept = 1\n')), hunks: [],
    oursProvenance: ['ours'], theirsProvenance: [] },
}
const deleteModify: MergeConflict = {
  path: 'src/dropped.ts',
  ancestor: blob('base-4', 'export const dropped = 0\n'),
  ours: null,
  theirs: blob('theirs-4', 'export const dropped = 2\n'),
  hunks: [],
  editor: { content: Array.from(encoder.encode('export const dropped = 2\n')), hunks: [],
    oursProvenance: [], theirsProvenance: ['theirs'] },
}
const binary: MergeConflict = {
  path: 'assets/logo.png',
  ancestor: null,
  ours: rawBlob('ours-5', [137, 80, NUL, 78]),
  theirs: rawBlob('theirs-5', [137, 80, NUL, 71]),
  hunks: [],
  editor: null,
}

describe('useConflicts classification', () => {
  it('classifies a both-modified conflict', () => {
    expect(conflictCase(bothModified)).toBe('bothModified')
  })

  it('classifies an add/add conflict as addAdd when no ancestor exists', () => {
    expect(addAdd.ancestor).toBeNull()
    expect(conflictCase(addAdd)).toBe('addAdd')
  })

  it('classifies a modify/delete conflict when the incoming side deleted the file', () => {
    expect(modifyDelete.theirs).toBeNull()
    expect(conflictCase(modifyDelete)).toBe('modifyDelete')
  })

  it('classifies a delete/modify conflict when this side deleted the file', () => {
    expect(deleteModify.ours).toBeNull()
    expect(conflictCase(deleteModify)).toBe('deleteModify')
  })

  it('covers every declared conflict case exactly once', () => {
    const fixtures = [bothModified, addAdd, modifyDelete, deleteModify]
    expect(fixtures.length).toBeGreaterThan(0)
    expect(fixtures).toHaveLength(CONFLICT_CASES.length)
    const kinds = fixtures.map(conflictCase)
    expect(new Set(kinds).size).toBe(CONFLICT_CASES.length)
    CONFLICT_CASES.forEach((kind) => expect(kinds).toContain(kind))
  })
})

describe('useConflicts validation', () => {
  it('accepts a well-formed conflict', () => {
    expect(isMergeConflict(bothModified)).toBe(true)
  })

  it('rejects a conflict where neither side is present', () => {
    expect(isMergeConflict({ ...bothModified, ours: null, theirs: null })).toBe(false)
  })

  it('rejects a conflict with an empty path', () => {
    expect(isMergeConflict({ ...bothModified, path: '  ' })).toBe(false)
  })

  it('rejects blob content that is not a byte array', () => {
    expect(isMergeConflict({ ...bothModified, ours: { oid: 'x', mode: FILE_MODE, content: 'text' } })).toBe(false)
  })

  it('rejects a hunk whose sides are missing', () => {
    expect(isMergeConflict({ ...bothModified, hunks: [{ ancestor: null }] })).toBe(false)
    expect(isMergeConflict({ ...bothModified, hunks: [{ ...bothModified.hunks[0]!, oursStart: -1 }] })).toBe(false)
  })

  it('accepts an array of distinct conflicts', () => {
    const payload = [bothModified, addAdd, modifyDelete, deleteModify]
    expect(payload.length).toBeGreaterThan(0)
    expect(isMergeConflictArray(payload)).toBe(true)
  })

  it('rejects an array with duplicate paths', () => {
    expect(isMergeConflictArray([bothModified, { ...bothModified }])).toBe(false)
  })

  it('rejects a payload that is not an array', () => {
    expect(isMergeConflictArray({ path: bothModified.path })).toBe(false)
  })
})

describe('useConflicts text', () => {
  it('decodes utf-8 content', () => {
    expect(decodeConflictText(Array.from(encoder.encode('héllo\n')))).toBe('héllo\n')
  })

  it('refuses to decode content holding a NUL byte', () => {
    expect(decodeConflictText([104, NUL, 105])).toBeNull()
  })

  it('refuses to decode invalid utf-8 instead of substituting characters', () => {
    expect(decodeConflictText([INVALID_UTF8, INVALID_UTF8])).toBeNull()
  })

  it('round-trips merged text through encode and decode', () => {
    const text = 'let merged = 1;\n'
    expect(decodeConflictText(encodeConflictText(text))).toBe(text)
  })
})

describe('useConflicts rows', () => {
  it('exposes decoded sides and hunks for a text conflict', () => {
    const row = conflictRow(bothModified)
    expect(row.binary).toBe(false)
    expect(bothModified.hunks.length).toBeGreaterThan(0)
    expect(row.hunks).toHaveLength(bothModified.hunks.length)
    expect(row.ours).toBe('let ours = 1;\n')
    expect(row.theirs).toBe('let theirs = 1;\n')
    expect(row.ancestor).toBe('let base = 1;\n')
    expect(row.seed).toBe(row.ours)
  })

  it('seeds the merged buffer from theirs when this side deleted the file', () => {
    const row = conflictRow(deleteModify)
    expect(row.ours).toBeNull()
    expect(row.seed).toBe('export const dropped = 2\n')
  })

  it('makes out-of-range and mismatched editor hunks unavailable', () => {
    const original = bothModified.editor
    if (original === null) throw new Error('text fixture needs an editor')
    const outOfRange = conflictRow({ ...bothModified, editor: {
      ...original, hunks: [{ startLine: 2, endLine: 3 }],
    } })
    const mismatched = conflictRow({ ...bothModified, editor: {
      ...original, content: Array.from(encoder.encode('different text\n')),
    } })
    expect(outOfRange.editor).toEqual({ kind: 'unavailable' })
    expect(mismatched.editor).toEqual({ kind: 'unavailable' })
    expect(outOfRange.seed).toBe('')
  })

  it('rejects side ranges that do not select their own stage hunk text', () => {
    const source = bothModified.hunks[0]
    if (source === undefined) throw new Error('text fixture needs a hunk')
    const ours = conflictRow({ ...bothModified, hunks: [{ ...source, oursStart: 1, oursEnd: 1 }] })
    const theirs = conflictRow({ ...bothModified, hunks: [{ ...source, theirsStart: 0, theirsEnd: 0, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' }] })
    expect(ours.editor).toEqual({ kind: 'unavailable' })
    expect(theirs.editor).toEqual({ kind: 'unavailable' })
  })

  it('keeps working and stage offsets separate when context lines differ', () => {
    const source = bothModified.hunks[0]
    if (source === undefined) throw new Error('text fixture needs a hunk')
    const working = 'head\nours-context\ntheirs-context\nlet ours = 1;\ntail\n'
    const ours = 'head\nours-context\nlet ours = 1;\ntail\n'
    const theirs = 'head\ntheirs-context\nlet theirs = 1;\ntail\n'
    const conflict: MergeConflict = {
      ...bothModified,
      ours: blob('ours-context', ours),
      theirs: blob('theirs-context', theirs),
      hunks: [{ ...source, oursStart: 2, oursEnd: 3, theirsStart: 2, theirsEnd: 3, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' }],
      editor: { content: Array.from(encoder.encode(working)),
        hunks: [{ startLine: 3, endLine: 4 }],
        oursProvenance: ['common', 'ours', 'ours', 'common'],
        theirsProvenance: ['common', 'theirs', 'theirs', 'common'] },
    }
    const editor = conflictRow(conflict).editor
    expect(editor.kind).toBe('ready')
    if (editor.kind !== 'ready') throw new Error('stage ranges should be ready')
    expect(editor.ranges).toEqual([{ start: working.indexOf('let ours'), end: working.indexOf('tail') }])
    expect(editor.oursRanges).toEqual([{ start: ours.indexOf('let ours'), end: ours.indexOf('tail') }])
    expect(editor.theirsRanges).toEqual([{ start: theirs.indexOf('let theirs'), end: theirs.indexOf('tail') }])
  })

  it('marks a binary conflict and blanks its text and hunks', () => {
    const row = conflictRow(binary)
    expect(row.binary).toBe(true)
    expect(row.ours).toBeNull()
    expect(row.theirs).toBeNull()
    expect(row.hunks).toHaveLength(0)
    expect(row.seed).toBe('')
  })

  it('treats undecodable hunk fragments as binary', () => {
    const conflict: MergeConflict = {
      ...bothModified,
      hunks: [{ ...bothModified.hunks[0]!, ours: [INVALID_UTF8] }],
    }
    const row = conflictRow(conflict)
    expect(row.binary).toBe(true)
    expect(row.hunks).toHaveLength(0)
  })
})

describe('useConflicts helpers', () => {
  it('drops entries whose path is no longer conflicted', () => {
    const source = { [bothModified.path]: 'a', [addAdd.path]: 'b' }
    expect(Object.keys(source).length).toBeGreaterThan(0)
    const retained = retainPaths(source, new Set([bothModified.path]))
    expect(Object.keys(retained)).toEqual([bothModified.path])
  })

  it('keeps a typed ipc error code', () => {
    expect(conflictError({ code: 'conflict', message: 'index is locked' }))
      .toEqual({ code: 'conflict', message: 'index is locked' })
  })

  it('falls back to the ipc code for an unrecognised code', () => {
    expect(conflictError({ code: 'teapot', message: 'unexpected' }))
      .toEqual({ code: 'ipc', message: 'unexpected' })
  })

  it('converts a thrown error into a typed ipc error', () => {
    expect(conflictError(new Error('bridge closed'))).toEqual({ code: 'ipc', message: 'bridge closed' })
  })
})
