import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { CONFLICT_COPY } from '@/constants/conflict'
import { useConflictStore } from '@/stores/conflict'
import { useMessagesStore } from '@/stores/messages'
import type { ConflictBlob, ConflictResolution, IpcError, MergeConflict } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getMergeConflicts: vi.fn(), resolveMergeConflicts: vi.fn(),
  getBranchIntegrationConflicts: vi.fn(), resolveBranchIntegrationConflicts: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const REPO = '/repo'
const FILE_MODE = 33188
const NUL = 0
const encoder = new TextEncoder()

function blob(oid: string, text: string): ConflictBlob {
  return { oid, mode: FILE_MODE, content: Array.from(encoder.encode(text)) }
}

const bothModified: MergeConflict = {
  path: 'crates/git-engine/src/lib.rs',
  ancestor: blob('base-1', 'let base = 1;\n'),
  ours: blob('ours-1', 'let ours = 1;\n'),
  theirs: blob('theirs-1', 'let theirs = 1;\n'),
  hunks: [
    { ancestor: Array.from(encoder.encode('let base = 1;\n')), ours: Array.from(encoder.encode('let ours = 1;\n')), theirs: Array.from(encoder.encode('let theirs = 1;\n')), oursStart: 0, oursEnd: 1, theirsStart: 0, theirsEnd: 1, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' },
    { ancestor: null, ours: [], theirs: [], oursStart: 1, oursEnd: 1, theirsStart: 1, theirsEnd: 1, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' },
  ],
  editor: { content: Array.from(encoder.encode('let ours = 1;\n')),
    hunks: [{ startLine: 0, endLine: 1 }, { startLine: 1, endLine: 1 }],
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
  ours: { oid: 'ours-5', mode: FILE_MODE, content: [137, 80, NUL, 78] },
  theirs: { oid: 'theirs-5', mode: FILE_MODE, content: [137, 80, NUL, 71] },
  hunks: [],
  editor: null,
}
const conflicts = [bothModified, addAdd, modifyDelete, deleteModify, binary]
const failure: IpcError = { code: 'conflict', message: 'the index is locked' }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: conflicts })
  commands.resolveMergeConflicts.mockResolvedValue({ status: 'ok', data: null })
  commands.getBranchIntegrationConflicts.mockResolvedValue({ status: 'ok', data: conflicts })
  commands.resolveBranchIntegrationConflicts.mockResolvedValue({ status: 'ok', data: null })
})

async function readyStore() {
  const store = useConflictStore()
  await store.loadConflicts(REPO)
  expect(store.conflicts.length).toBeGreaterThan(0)
  expect(store.conflicts).toHaveLength(conflicts.length)
  expect(store.loadState).toBe('ready')
  return store
}

function resolveEverything(store: ReturnType<typeof useConflictStore>): void {
  store.chooseSide(bothModified.path, 'merged')
  store.chooseSide(addAdd.path, 'theirs')
  store.chooseSide(modifyDelete.path, 'ours')
  store.chooseSide(deleteModify.path, 'theirs')
  store.chooseSide(binary.path, 'ours')
}

function sentResolutions(): ConflictResolution[] {
  const call = commands.resolveMergeConflicts.mock.calls.at(0)
  if (call === undefined) throw new Error('resolveMergeConflicts was never called')
  const [repoPath, resolutions] = call as [string, ConflictResolution[]]
  expect(repoPath).toBe(REPO)
  return resolutions
}

function expectFailureMessage(text: string): void {
  const messages = useMessagesStore().items.filter(item => item.severity === 'error')
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ text, count: 1 })
}

describe('conflict store loading', () => {
  it('loads conflicts and selects the first file', async () => {
    const store = await readyStore()
    expect(store.selectedPath).toBe(bothModified.path)
    expect(store.rows).toHaveLength(conflicts.length)
    expect(store.resolvedCount).toBe(0)
    expect(store.unresolvedCount).toBe(conflicts.length)
  })

  it('records a typed error instead of conflicts when the backend fails', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'error', error: failure })
    const store = useConflictStore()
    await store.loadConflicts(REPO)
    expect(store.loadState).toBe('error')
    expect(store.error).toEqual(failure)
    expect(store.conflicts).toHaveLength(0)
  })

  it('rejects a malformed conflict payload rather than rendering it', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [{ path: 'x', ancestor: null, ours: null, theirs: null, hunks: [] }] })
    const store = useConflictStore()
    await store.loadConflicts(REPO)
    expect(store.loadState).toBe('error')
    expect(store.error).toEqual({ code: 'validation', message: CONFLICT_COPY.invalid })
  })

  it('seeds a merged buffer for every text conflict', async () => {
    const store = await readyStore()
    const seeded = Object.keys(store.mergedText)
    expect(seeded.length).toBeGreaterThan(0)
    expect(seeded).toHaveLength(conflicts.length - 1)
    expect(seeded).not.toContain(binary.path)
    expect(store.mergedText[bothModified.path]).toBe('let ours = 1;\n')
  })
})

describe('conflict store choices', () => {
  it('invalidates resolved and unresolved counts when a choice is made', async () => {
    const store = await readyStore()
    const conflictCount = store.conflicts.length
    expect(conflictCount).toBeGreaterThan(0)
    expect(store.resolvedCount).toBe(0)
    expect(store.unresolvedCount).toBe(conflictCount)

    store.chooseSide(addAdd.path, 'theirs')

    expect(store.resolvedCount).toBe(1)
    expect(store.unresolvedCount).toBe(conflictCount - 1)
  })

  it('resolves an add/add conflict by taking theirs', async () => {
    const store = await readyStore()
    store.chooseSide(addAdd.path, 'theirs')
    const resolution = store.resolutions.find((entry) => entry.path === addAdd.path)
    expect(store.resolutions).toHaveLength(1)
    expect(resolution).toEqual({ path: addAdd.path, choice: { kind: 'theirs' } })
  })

  it('resolves a modify/delete conflict by keeping ours', async () => {
    const store = await readyStore()
    store.chooseSide(modifyDelete.path, 'ours')
    expect(store.resolutions).toHaveLength(1)
    expect(store.resolutions.at(0)).toEqual({ path: modifyDelete.path, choice: { kind: 'ours' } })
  })

  it('resolves a delete/modify conflict by taking theirs', async () => {
    const store = await readyStore()
    store.chooseSide(deleteModify.path, 'theirs')
    expect(store.resolutions).toHaveLength(1)
    expect(store.resolutions.at(0)).toEqual({ path: deleteModify.path, choice: { kind: 'theirs' } })
  })

  it('resolves a both-modified conflict with an edited merged buffer', async () => {
    const store = await readyStore()
    store.chooseSide(bothModified.path, 'merged')
    store.updateMergedText(bothModified.path, 'let merged = 1;\n')
    expect(store.resolutions).toHaveLength(1)
    expect(store.resolutions.at(0)).toEqual({
      path: bothModified.path,
      choice: { kind: 'merged', content: Array.from(encoder.encode('let merged = 1;\n')) },
    })
  })

  it('refuses a merged choice on a binary conflict', async () => {
    const store = await readyStore()
    store.chooseSide(binary.path, 'merged')
    expect(store.choices[binary.path]).toBeUndefined()
    expectFailureMessage(CONFLICT_COPY.binaryMerge)
    store.chooseSide(binary.path, 'ours')
    expect(store.choices[binary.path]).toBe('ours')
    expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
  })

  it('refuses merged text for a binary conflict', async () => {
    const store = await readyStore()
    store.updateMergedText(binary.path, 'not text')
    expect(store.mergedText[binary.path]).toBeUndefined()
    expectFailureMessage(CONFLICT_COPY.binaryMerge)
  })

  it('fails a choice on an unknown path instead of silently ignoring it', async () => {
    const store = await readyStore()
    store.chooseSide('src/never-conflicted.ts', 'ours')
    expect(store.choices['src/never-conflicted.ts']).toBeUndefined()
    expectFailureMessage(CONFLICT_COPY.unknownPath)
  })

  it('keeps hunk navigation inside the hunk set', async () => {
    const store = await readyStore()
    expect(bothModified.hunks.length).toBeGreaterThan(1)
    expect(store.selectedHunkIndex).toBe(0)
    store.previousHunk()
    expect(store.selectedHunkIndex).toBe(0)
    store.nextHunk()
    expect(store.selectedHunkIndex).toBe(1)
    store.nextHunk()
    expect(store.selectedHunkIndex).toBe(bothModified.hunks.length - 1)
  })
})

describe('conflict store submission', () => {
  it('routes a retained branch rebase conflict through the admitted repository', async () => {
    const store = useConflictStore()
    const request = {
      sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase' as const,
    }
    const sequencer = '/repo/.git/branch-rebase-sequencer'
    const pause = { sequencerPath: sequencer, editCommitOid: request.expectedSourceOid, nextStepIndex: 1 }
    const admission = { repoPath: REPO, sourceWorktreePath: '/repo/.worktrees/source', request, pause }
    await store.loadConflicts(sequencer, null, admission)
    expect(store.conflicts.length).toBeGreaterThan(0)
    expect(commands.getBranchIntegrationConflicts).toHaveBeenCalledWith(REPO, admission.sourceWorktreePath, sequencer, request, pause)
    expect(commands.getMergeConflicts).not.toHaveBeenCalled()
    resolveEverything(store)
    await expect(store.submit()).resolves.toBe(true)
    expect(commands.resolveBranchIntegrationConflicts).toHaveBeenCalledWith(REPO, admission.sourceWorktreePath, sequencer, request, pause, expect.any(Array))
    expect(commands.resolveMergeConflicts).not.toHaveBeenCalled()
  })
  it('routes a temporary branch merge through the admitted repository', async () => {
    const store = useConflictStore()
    const request = {
      sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'merge' as const,
    }
    const worktreePath = '/repo/.gitvane-integration-merged'
    await store.loadConflicts(worktreePath, null, { repoPath: REPO, sourceWorktreePath: null, request, pause: null })
    expect(store.conflicts.length).toBeGreaterThan(0)
    expect(commands.getBranchIntegrationConflicts).toHaveBeenCalledWith(REPO, null, worktreePath, request, null)
    resolveEverything(store)
    await expect(store.submit()).resolves.toBe(true)
    expect(commands.resolveBranchIntegrationConflicts).toHaveBeenCalledWith(REPO, null, worktreePath, request, null, expect.any(Array))
  })
  it('never reaches the backend with a partial resolution set', async () => {
    const store = await readyStore()
    store.chooseSide(addAdd.path, 'ours')
    expect(store.resolutions.length).toBeGreaterThan(0)
    expect(store.resolutions.length).toBeLessThan(store.conflicts.length)
    expect(store.canSubmit).toBe(false)
    await expect(store.submit()).resolves.toBe(false)
    expect(commands.resolveMergeConflicts).not.toHaveBeenCalled()
    expectFailureMessage(CONFLICT_COPY.incomplete)
  })

  it('sends exactly one resolution per conflicted file', async () => {
    const store = await readyStore()
    resolveEverything(store)
    expect(store.canSubmit).toBe(true)
    await expect(store.submit()).resolves.toBe(true)
    expect(commands.resolveMergeConflicts).toHaveBeenCalledTimes(1)
    const resolutions = sentResolutions()
    expect(resolutions.length).toBeGreaterThan(0)
    expect(resolutions).toHaveLength(conflicts.length)
    expect(resolutions.map((entry) => entry.path)).toEqual(conflicts.map((conflict) => conflict.path))
    expect(new Set(resolutions.map((entry) => entry.choice.kind))).toEqual(new Set(['merged', 'theirs', 'ours']))
  })

  it('reloads the conflict set after a successful submission', async () => {
    const store = await readyStore()
    resolveEverything(store)
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [] })
    await expect(store.submit()).resolves.toBe(true)
    expect(commands.getMergeConflicts).toHaveBeenCalledTimes(2)
    expect(store.conflicts).toHaveLength(0)
    expect(store.submitting).toBe(false)
  })

  it('preserves merged buffers and choices when the backend rejects the resolutions', async () => {
    const store = await readyStore()
    resolveEverything(store)
    store.updateMergedText(bothModified.path, 'let merged = 42;\n')
    commands.resolveMergeConflicts.mockResolvedValue({ status: 'error', error: failure })
    await expect(store.submit()).resolves.toBe(false)
    expectFailureMessage(failure.message)
    expect(store.mergedText[bothModified.path]).toBe('let merged = 42;\n')
    expect(Object.keys(store.choices)).toHaveLength(conflicts.length)
    expect(store.choices[bothModified.path]).toBe('merged')
    expect(commands.getMergeConflicts).toHaveBeenCalledTimes(1)
    expect(store.submitting).toBe(false)
  })

  it('preserves merged buffers when the ipc bridge throws', async () => {
    const store = await readyStore()
    resolveEverything(store)
    store.updateMergedText(bothModified.path, 'let merged = 7;\n')
    commands.resolveMergeConflicts.mockRejectedValue(new Error('bridge closed'))
    await expect(store.submit()).resolves.toBe(false)
    expectFailureMessage('bridge closed')
    expect(store.mergedText[bothModified.path]).toBe('let merged = 7;\n')
  })

  it('refuses to submit without a repository', async () => {
    const store = useConflictStore()
    await expect(store.submit()).resolves.toBe(false)
    expect(commands.resolveMergeConflicts).not.toHaveBeenCalled()
    expectFailureMessage(CONFLICT_COPY.noRepository)
  })

  it('drops choices for paths that left the conflict set on reload', async () => {
    const store = await readyStore()
    resolveEverything(store)
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [bothModified] })
    await store.loadConflicts(REPO)
    expect(store.conflicts).toHaveLength(1)
    expect(Object.keys(store.choices)).toEqual([bothModified.path])
  })
})

describe('conflict store repository switching', () => {
  const OTHER_REPO = '/other-repo'

  it('keeps a typed merge draft across a switch to another repository and back', async () => {
    const store = await readyStore()
    const draftText = 'let merged = 999;\n'
    store.chooseSide(bothModified.path, 'merged')
    store.updateMergedText(bothModified.path, draftText)
    expect(store.mergedText[bothModified.path]).toBe(draftText)

    commands.getMergeConflicts.mockResolvedValueOnce({ status: 'ok', data: [addAdd] })
    await store.loadConflicts(OTHER_REPO)
    expect(store.repoPath).toBe(OTHER_REPO)
    expect(store.mergedText[bothModified.path]).toBeUndefined()

    commands.getMergeConflicts.mockResolvedValueOnce({ status: 'ok', data: conflicts })
    await store.loadConflicts(REPO)

    expect(store.repoPath).toBe(REPO)
    expect(store.mergedText[bothModified.path]).toBe(draftText)
    expect(store.choices[bothModified.path]).toBe('merged')
  })

  it('clears submitting instead of wedging it when the repository switches mid-submit', async () => {
    const store = await readyStore()
    resolveEverything(store)
    expect(store.canSubmit).toBe(true)

    let releaseSubmit: (value: { status: 'ok'; data: null }) => void = () => undefined
    commands.resolveMergeConflicts.mockImplementation(() => new Promise((resolve) => { releaseSubmit = resolve }))

    const submitPromise = store.submit()
    expect(store.submitting).toBe(true)

    commands.getMergeConflicts.mockResolvedValueOnce({ status: 'ok', data: [addAdd] })
    await store.loadConflicts(OTHER_REPO)

    expect(store.submitting).toBe(false)
    expect(store.repoPath).toBe(OTHER_REPO)

    releaseSubmit({ status: 'ok', data: null })
    await expect(submitPromise).resolves.toBe(false)

    expect(store.submitting).toBe(false)
    store.chooseSide(addAdd.path, 'theirs')
    expect(store.canSubmit).toBe(true)
  })
})
