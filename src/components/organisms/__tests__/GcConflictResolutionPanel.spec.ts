import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcConflictMergedEditor from '@/components/molecules/GcConflictMergedEditor.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import { CONFLICT_COPY } from '@/constants/conflict'
import { useConflictStore } from '@/stores/conflict'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { ConflictBlob, IpcError, MergeConflict } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getMergeConflicts: vi.fn(), resolveMergeConflicts: vi.fn(),
  getBranchIntegrationConflicts: vi.fn(), resolveBranchIntegrationConflicts: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

enableAutoUnmount(afterEach)

const REPO = '/repo'
const FILE_MODE = 33188
const NUL = 0
const TWO_HUNK_RESULT_LINE_COUNT = 5
const encoder = new TextEncoder()

function blob(oid: string, text: string): ConflictBlob {
  return { oid, mode: FILE_MODE, content: Array.from(encoder.encode(text)) }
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
const twoHunks: MergeConflict = {
  path: 'src/two-hunks.ts',
  ancestor: blob('base-two', 'shared\nbase-a\nmiddle\nbase-b\n'),
  ours: blob('ours-two', 'shared\nours-a\nmiddle\nours-b\n'),
  theirs: blob('theirs-two', 'shared\ntheirs-a\nmiddle\ntheirs-b\n'),
  hunks: [
    { ancestor: Array.from(encoder.encode('base-a\n')), ours: Array.from(encoder.encode('ours-a\n')), theirs: Array.from(encoder.encode('theirs-a\n')), oursStart: 1, oursEnd: 2, theirsStart: 1, theirsEnd: 2, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' },
    { ancestor: Array.from(encoder.encode('base-b\n')), ours: Array.from(encoder.encode('ours-b\n')), theirs: Array.from(encoder.encode('theirs-b\n')), oursStart: 3, oursEnd: 4, theirsStart: 3, theirsEnd: 4, markerStartLine: 1, markerEndLine: 5, oursLabel: 'ours', theirsLabel: 'theirs' },
  ],
  editor: { content: Array.from(encoder.encode('shared\nours-a\nmiddle\nours-b\n')),
    hunks: [{ startLine: 1, endLine: 2 }, { startLine: 3, endLine: 4 }],
    oursProvenance: ['common', 'ours', 'common', 'ours'],
    theirsProvenance: ['common', 'theirs', 'common', 'theirs'] },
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
  vi.resetAllMocks()
  commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: conflicts })
  commands.resolveMergeConflicts.mockResolvedValue({ status: 'ok', data: null })
  commands.getBranchIntegrationConflicts.mockResolvedValue({ status: 'ok', data: conflicts })
  commands.resolveBranchIntegrationConflicts.mockResolvedValue({ status: 'ok', data: null })
})

async function mountPanel() {
  const pinia = createPinia()
  const store = useConflictStore(pinia)
  const wrapper = mount(GcConflictResolutionPanel, {
    props: { repoPath: REPO, ourLabel: 'main', theirLabel: 'agent/worktree-pool' },
    global: { plugins: [pinia] },
  })
  await flushPromises()
  expect(commands.getMergeConflicts).toHaveBeenCalledTimes(1)
  const files = wrapper.findAll('[data-conflict-file]')
  expect(files.length).toBeGreaterThan(0)
  expect(files).toHaveLength(conflicts.length)
  return { wrapper, store, pinia }
}

it('renders the paused stack conflict agent hook in the resolver view', async () => {
  const pinia = createPinia()
  const wrapper = mount(GcConflictResolutionPanel, {
    props: { repoPath: REPO },
    slots: { agent: '<div data-conflict-agent-slot></div>' },
    global: { plugins: [pinia] },
  })
  await flushPromises()
  expect(wrapper.find('[data-conflict-agent-slot]').exists()).toBe(true)
  expect(wrapper.find('[data-conflict-agent-slot]').element.parentElement).toBe(wrapper.element)
})

type PanelWrapper = Awaited<ReturnType<typeof mountPanel>>['wrapper']

async function selectFile(wrapper: PanelWrapper, path: string) {
  const row = wrapper.find(`[data-path="${path}"]`)
  expect(row.exists()).toBe(true)
  await row.trigger('click')
  await flushPromises()
}

describe('GcConflictResolutionPanel rendering', () => {
  it('tints each conflict line and emphasizes the differing words', async () => {
    const { wrapper } = await mountPanel()
    const ours = wrapper.get('[data-side="ours"] [data-conflict-line]')
    const theirs = wrapper.get('[data-side="theirs"] [data-conflict-line]')
    expect(ours.classes()).toContain('bg-ours-bg')
    expect(theirs.classes()).toContain('bg-theirs-bg')
    expect(ours.classes()).toContain('text-tx')
    expect(theirs.classes()).toContain('text-tx')
    expect(ours.get('[aria-label="Ours"]').text()).toBe(CONFLICT_COPY.markers.ours)
    expect(theirs.get('[aria-label="Theirs"]').text()).toBe(CONFLICT_COPY.markers.theirs)
    expect(ours.get('[data-word-change]').text()).toBe('ours')
    expect(theirs.get('[data-word-change]').text()).toBe('theirs')
    expect(ours.get('[data-word-change]').classes()).toContain('underline')
  })

  it('marks unresolved and source lines, then follows the next hunk in the editable result', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [twoHunks] })
    const pinia = createPinia()
    const store = useConflictStore(pinia)
    const wrapper = mount(GcConflictResolutionPanel, {
      props: { repoPath: REPO }, global: { plugins: [pinia] },
    })
    await flushPromises()
    const initial = wrapper.findAll('[data-merged-mirror] [data-provenance]')
    expect(initial).toHaveLength(TWO_HUNK_RESULT_LINE_COUNT)
    expect(initial[1]?.attributes('data-provenance')).toBe('unresolved')
    expect(initial[1]?.classes()).toContain('bg-diff-hunk-bg')
    expect(initial[1]?.text()).toContain(CONFLICT_COPY.markers.unresolved)
    expect(wrapper.get('[data-hunk-summary]').text()).toContain('2 unresolved hunks')
    expect(wrapper.get('[data-hunk-summary]').text()).toContain('Hunk 2: Unresolved hunk')
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('hunk 2 of 2, Unresolved hunk, unresolved')
    expect(wrapper.get('[data-active-hunk]').text()).toContain('ours-a')
    await wrapper.get('[data-next-hunk]').trigger('click')
    expect(wrapper.get('[data-active-hunk]').text()).toContain('ours-b')
    expect(wrapper.get('[data-previous-hunk]').attributes('aria-label')).toContain('hunk 1 of 2, Unresolved hunk, unresolved')
    expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')[3]?.attributes('data-provenance')).toBe('unresolved')
    await wrapper.get('[data-previous-hunk]').trigger('click')
    await wrapper.get('[data-choose="theirs"]').trigger('click')
    expect(wrapper.get<HTMLTextAreaElement>('[data-merged-text]').element.value).toBe('shared\ntheirs-a\nmiddle\ntheirs-b\n')
    const accepted = wrapper.findAll('[data-merged-mirror] [data-provenance]')
    expect(accepted).toHaveLength(TWO_HUNK_RESULT_LINE_COUNT)
    expect(accepted[0]?.attributes('data-provenance')).toBe('common')
    expect(accepted[1]?.attributes('data-provenance')).toBe('theirs')
    expect(accepted[1]?.classes()).toContain('bg-theirs-bg')
    expect(accepted[1]?.text()).toContain(CONFLICT_COPY.markers.theirs)
    expect(wrapper.get('[data-hunk-summary]').text()).toContain('Hunk 2: Theirs')
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('hunk 2 of 2, Theirs, resolved')
    const secondHunkLine = accepted.find((line) => line.text().includes('theirs-b'))
    expect(secondHunkLine).toBeDefined()
    if (secondHunkLine === undefined) throw new Error('Second hunk line is missing')
    const secondHunkOffset = 80
    Object.defineProperty(secondHunkLine.element, 'offsetTop', { value: secondHunkOffset })
    await wrapper.get('[data-next-hunk]').trigger('click')
    expect(store.selectedHunkIndex).toBe(1)
    expect(wrapper.get('[data-active-hunk]').text()).toContain('theirs-b')
    await flushPromises()
    expect(wrapper.get<HTMLTextAreaElement>('[data-merged-text]').element.scrollTop).toBe(secondHunkOffset)
    await wrapper.get('[data-previous-hunk]').trigger('click')
    expect(wrapper.get('[data-active-hunk]').text()).toContain('theirs-a')
    await wrapper.get('[data-merged-text]').setValue('shared\nmanual-a\nmiddle\ntheirs-b\n')
    expect(store.choices[twoHunks.path]).toBe('merged')
    expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')[1]?.attributes('data-provenance')).toBe('manual')
    expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')[1]?.classes()).toContain('bg-acbg')
  })

  it('forwards the paused rebase request and pause to conflict loading', async () => {
    const request = {
      sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase' as const,
    }
    const sequencerPath = '/repo/.git/rebase-sequencer'
    const sourceWorktreePath = '/repo/.worktrees/source'
    const pause = { sequencerPath, editCommitOid: request.expectedSourceOid, nextStepIndex: 1 }
    const pinia = createPinia()
    mount(GcConflictResolutionPanel, {
      props: {
        repoPath: sequencerPath, scopeRepoPath: REPO, sourceWorktreePath,
        rebaseRequest: request, rebasePause: pause,
      },
      global: { plugins: [pinia] },
    })
    await flushPromises()
    expect(commands.getBranchIntegrationConflicts)
      .toHaveBeenCalledWith(REPO, sourceWorktreePath, sequencerPath, request, pause)
    expect(commands.getMergeConflicts).not.toHaveBeenCalled()
  })

  it('lists every conflicted file and the merge it belongs to', async () => {
    const { wrapper, pinia } = await mountPanel()
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.merging('agent/worktree-pool', 'main'))
    expect(wrapper.get('[data-resolved-count]').text()).toBe(CONFLICT_COPY.resolvedOf(0, conflicts.length))
    expect(wrapper.get('[data-remaining]').text()).toBe(CONFLICT_COPY.remaining(conflicts.length))
    expect(wrapper.find('[role="progressbar"]').exists()).toBe(false)
    expect(useBackgroundTasksStore(pinia).tasks[0]?.progress).toEqual({ completed: 0, total: conflicts.length })
  })

  it('shows ours, result and theirs, and reveals the ancestor on request', async () => {
    const { wrapper } = await mountPanel()
    expect(wrapper.find('[data-side="ours"]').exists()).toBe(true)
    expect(wrapper.find('[data-merged-editor]').exists()).toBe(true)
    expect(wrapper.find('[data-side="theirs"]').exists()).toBe(true)
    expect(wrapper.find('[data-side="ancestor"]').exists()).toBe(false)
    await wrapper.get('[data-toggle-ancestor]').trigger('click')
    expect(wrapper.get('[data-side="ancestor"]').text()).toContain('let base = 1;')
  })

  it('announces an add/add conflict as having no common ancestor', async () => {
    const { wrapper } = await mountPanel()
    await selectFile(wrapper, addAdd.path)
    const notice = wrapper.get('[data-conflict-case]')
    expect(notice.attributes('data-case')).toBe('addAdd')
    expect(notice.text()).toContain(CONFLICT_COPY.cases.addAdd)
    expect(notice.text()).toContain(CONFLICT_COPY.caseDetails.addAdd)
    expect(notice.text()).not.toContain(CONFLICT_COPY.absent.ancestor)
  })

  it('names the branches on both side panes and in the header', async () => {
    const { wrapper } = await mountPanel()
    expect(wrapper.get('[data-side="ours"] header span').text()).toBe(CONFLICT_COPY.sideWithBranch(CONFLICT_COPY.sides.ours, 'main'))
    expect(wrapper.get('[data-side="theirs"] header span').text())
      .toBe(CONFLICT_COPY.sideWithBranch(CONFLICT_COPY.sides.theirs, 'agent/worktree-pool'))
    expect(wrapper.get('[data-merging]').text()).not.toContain(CONFLICT_COPY.sides.ours)
  })

  it('names only the current branch when the merge source is not known', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ theirLabel: null })
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.mergingInto('main'))
    expect(wrapper.get('[data-side="theirs"] header span').text()).toBe(CONFLICT_COPY.sides.theirs)
  })

  it('names an external merge source ref in the header and incoming side', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ theirLabel: 'refs/heads/feature/external' })
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.merging('feature/external', 'main'))
    expect(wrapper.get('[data-side="theirs"] header span').text())
      .toBe(CONFLICT_COPY.sideWithBranch(CONFLICT_COPY.sides.theirs, 'feature/external'))
    await wrapper.setProps({ theirLabel: 'refs/remotes/origin/feature/external' })
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.merging('origin/feature/external', 'main'))
  })

  it('omits the header when no branch is known', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ ourLabel: null, theirLabel: null })
    expect(wrapper.find('[data-merging]').exists()).toBe(false)
  })

  it('prefers the merge request refs over the labels', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ mergeRequest: {
      sourceRef: 'refs/heads/feature/conflict', targetRef: 'refs/heads/release',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'merge',
    } })
    await flushPromises()
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.merging('feature/conflict', 'release'))
    expect(wrapper.get('[data-side="ours"] header span').text()).toContain('release')
  })

  it('describes a rebase with its source and target branches', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ rebaseRequest: {
      sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase',
    } })
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.rebasing('feature', 'main'))
  })

  it('announces a modify/delete conflict and marks the incoming side deleted', async () => {
    const { wrapper } = await mountPanel()
    await selectFile(wrapper, modifyDelete.path)
    expect(wrapper.get('[data-conflict-case]').attributes('data-case')).toBe('modifyDelete')
    expect(wrapper.get('[data-side="theirs"]').text()).toContain(CONFLICT_COPY.absent.theirs)
    expect(wrapper.get('[data-side="ours"]').text()).toContain('export const kept = 1')
  })

  it('announces a delete/modify conflict and marks this side deleted', async () => {
    const { wrapper } = await mountPanel()
    await selectFile(wrapper, deleteModify.path)
    expect(wrapper.get('[data-conflict-case]').attributes('data-case')).toBe('deleteModify')
    expect(wrapper.get('[data-side="ours"]').text()).toContain(CONFLICT_COPY.absent.ours)
    expect(wrapper.get('[data-side="theirs"]').text()).toContain('export const dropped = 2')
  })

  it('offers no merged-text editor for a binary conflict, only side choices', async () => {
    const { wrapper } = await mountPanel()
    await selectFile(wrapper, binary.path)
    expect(wrapper.findComponent(GcConflictMergedEditor).exists()).toBe(false)
    expect(wrapper.find('[data-merged-text]').exists()).toBe(false)
    expect(wrapper.find('[data-choose="ours"]').exists()).toBe(true)
    expect(wrapper.find('[data-choose="theirs"]').exists()).toBe(true)
    expect(wrapper.get('[data-side="ours"]').text()).toContain(CONFLICT_COPY.binaryPane)
  })

  it('shows unavailable result for a mismatched editor range and keeps side choices', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [{
      ...bothModified,
      editor: { ...bothModified.editor!, hunks: [{ startLine: 2, endLine: 3 }] },
    }, ...conflicts.slice(1)] })
    const { wrapper } = await mountPanel()
    expect(wrapper.get('[data-merged-unavailable]').text()).toBe(CONFLICT_COPY.resultUnavailable)
    expect(wrapper.findComponent(GcConflictMergedEditor).exists()).toBe(false)
    expect(wrapper.find('[data-choose="ours"]').exists()).toBe(true)
  })

  it('clears hunk provenance when switching to an unavailable result', async () => {
    const unavailable = {
      ...twoHunks,
      path: 'src/unavailable.ts',
      editor: { ...twoHunks.editor!,
        hunks: [{ startLine: 0, endLine: 1 }, { startLine: 3, endLine: 4 }] },
    }
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [twoHunks, unavailable] })
    const pinia = createPinia()
    const store = useConflictStore(pinia)
    const wrapper = mount(GcConflictResolutionPanel, {
      props: { repoPath: REPO }, global: { plugins: [pinia] },
    })
    await flushPromises()
    expect(wrapper.findAll('[data-conflict-file]')).toHaveLength(2)
    await wrapper.get('[data-choose="theirs"]').trigger('click')
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('Theirs, resolved')
    await wrapper.get(`[data-path="${unavailable.path}"]`).trigger('click')
    expect(store.selectedPath).toBe(unavailable.path)
    expect(wrapper.find('[data-merged-text]').exists()).toBe(false)
    expect(wrapper.get('[data-merged-unavailable]').text()).toBe(CONFLICT_COPY.resultUnavailable)
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('Unresolved hunk, unresolved')
  })

  it('announces every chosen hunk when the merged editor is unavailable', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [{ ...twoHunks, editor: null }, ...conflicts.slice(1)] })
    const { wrapper, store } = await mountPanel()
    expect(wrapper.findComponent(GcConflictMergedEditor).exists()).toBe(false)
    await wrapper.get('[data-choose="ours"]').trigger('click')
    expect(store.choices[twoHunks.path]).toBe('ours')
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('Ours, resolved')
    await wrapper.get('[data-next-hunk]').trigger('click')
    expect(wrapper.get('[data-previous-hunk]').attributes('aria-label')).toContain('Ours, resolved')
    await wrapper.get('[data-choose="theirs"]').trigger('click')
    expect(wrapper.get('[data-previous-hunk]').attributes('aria-label')).toContain('Theirs, resolved')
    await wrapper.get('[data-previous-hunk]').trigger('click')
    expect(wrapper.get('[data-next-hunk]').attributes('aria-label')).toContain('Theirs, resolved')
  })
})

describe('GcConflictResolutionPanel choices', () => {
  it('reaches every resolution choice from the UI', async () => {
    const { wrapper, store } = await mountPanel()
    await wrapper.get('[data-choose="ours"]').trigger('click')
    expect(store.choices[bothModified.path]).toBe('ours')
    await wrapper.get('[data-choose="theirs"]').trigger('click')
    expect(store.choices[bothModified.path]).toBe('theirs')
    await wrapper.get('[data-choose="merged"]').trigger('click')
    expect(store.choices[bothModified.path]).toBe('merged')
    expect(store.mergedText[bothModified.path]).toBe('let theirs = 1;\n')
    const kinds = Object.values(store.choices)
    expect(kinds.length).toBeGreaterThan(0)
    expect(kinds).toContain('merged')
  })

  it('sends the edited merged buffer for the selected file', async () => {
    const { wrapper, store } = await mountPanel()
    await wrapper.get('[data-choose="merged"]').trigger('click')
    await wrapper.get('[data-merged-text]').setValue('let merged = 1;\n')
    expect(store.mergedText[bothModified.path]).toBe('let merged = 1;\n')
    expect(store.resolutions.at(0)).toEqual({
      path: bothModified.path,
      choice: { kind: 'merged', content: Array.from(encoder.encode('let merged = 1;\n')) },
    })
  })

  it('marks a file resolved in the sidebar once it has a choice', async () => {
    const { wrapper, pinia } = await mountPanel()
    await wrapper.get('[data-choose="ours"]').trigger('click')
    expect(wrapper.get(`[data-path="${bothModified.path}"]`).attributes('data-resolved')).toBe('true')
    expect(wrapper.get('[data-resolved-count]').text()).toBe(CONFLICT_COPY.resolvedOf(1, conflicts.length))
    expect(useBackgroundTasksStore(pinia).tasks[0]?.progress).toEqual({ completed: 1, total: conflicts.length })
  })
})

describe('GcConflictResolutionPanel submission', () => {
  async function resolveAll(wrapper: PanelWrapper) {
    const paths = conflicts.map((conflict) => conflict.path)
    expect(paths.length).toBeGreaterThan(0)
    for (const path of paths) {
      await selectFile(wrapper, path)
      await wrapper.get('[data-choose="ours"]').trigger('click')
    }
  }

  it('keeps submission disabled and unsent until every file is resolved', async () => {
    const { wrapper } = await mountPanel()
    const submit = wrapper.get('[data-submit]')
    expect(submit.attributes('disabled')).toBeDefined()
    await wrapper.get('[data-choose="ours"]').trigger('click')
    await submit.trigger('click')
    await flushPromises()
    expect(commands.resolveMergeConflicts).not.toHaveBeenCalled()
  })

  it('shows the next rebase step after applying the last resolutions', async () => {
    const { wrapper } = await mountPanel()
    await wrapper.setProps({ rebaseRequest: {
      sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase',
    } })
    await flushPromises()
    await resolveAll(wrapper)
    commands.getMergeConflicts.mockResolvedValueOnce({ status: 'ok', data: [] })
    await wrapper.get('[data-submit]').trigger('click')
    await flushPromises()
    expect(commands.resolveMergeConflicts).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-conflict-ready]').text()).toBe('All conflicts resolved. Continue rebase to finish.')
    expect(wrapper.find('[data-conflict-empty]').exists()).toBe(false)
    expect(wrapper.find('[data-resolved-count]').exists()).toBe(false)
    expect(wrapper.find('aside').exists()).toBe(false)
    commands.getMergeConflicts.mockResolvedValueOnce({ status: 'ok', data: [] })
    await wrapper.setProps({ rebaseRequest: null })
    await flushPromises()
    expect(wrapper.get('[data-conflict-empty]').text()).toContain(CONFLICT_COPY.empty)
    expect(wrapper.find('[data-conflict-ready]').exists()).toBe(false)
  })

  it('submits one resolution per conflicted file', async () => {
    const { wrapper } = await mountPanel()
    await resolveAll(wrapper)
    const submit = wrapper.get('[data-submit]')
    expect(submit.attributes('disabled')).toBeUndefined()
    await submit.trigger('click')
    await flushPromises()
    expect(commands.resolveMergeConflicts).toHaveBeenCalledTimes(1)
    const call = commands.resolveMergeConflicts.mock.calls.at(0)
    if (call === undefined) throw new Error('resolveMergeConflicts was never called')
    expect(call[0]).toBe(REPO)
    expect(call[1]).toHaveLength(conflicts.length)
  })

  it('reports a typed failure and keeps the merged buffer on screen', async () => {
    const { wrapper, pinia } = await mountPanel()
    await resolveAll(wrapper)
    await selectFile(wrapper, bothModified.path)
    await wrapper.get('[data-choose="merged"]').trigger('click')
    await wrapper.get('[data-merged-text]').setValue('let merged = 42;\n')
    commands.resolveMergeConflicts.mockResolvedValue({ status: 'error', error: failure })
    await wrapper.get('[data-submit]').trigger('click')
    await flushPromises()
    const published = useMessagesStore(pinia).items.filter(item => item.text === failure.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.source).toBe(CONFLICT_COPY.submitFailed)
    expect(wrapper.find('[data-submit-error]').exists()).toBe(false)
    expect(wrapper.get<HTMLTextAreaElement>('[data-merged-text]').element.value).toBe('let merged = 42;\n')
    expect(commands.getMergeConflicts).toHaveBeenCalledTimes(1)
  })
})

describe('GcConflictResolutionPanel states', () => {
  it('recognizes a recovered rebase with no remaining conflicts', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = mount(GcConflictResolutionPanel, {
      props: { repoPath: REPO, rebaseRequest: {
        sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
        expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'rebase',
      } },
      global: { plugins: [createPinia()] },
    })
    await flushPromises()
    expect(commands.getMergeConflicts).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-conflict-ready]').text()).toBe('All conflicts resolved. Continue rebase to finish.')
    expect(wrapper.find('[data-resolved-count]').exists()).toBe(false)
    expect(wrapper.find('[data-conflict-empty]').exists()).toBe(false)
  })

  it('reports a load failure instead of an empty file list', async () => {
    commands.getMergeConflicts.mockResolvedValue({ status: 'error', error: failure })
    const pinia = createPinia()
    const wrapper = mount(GcConflictResolutionPanel, { props: { repoPath: REPO }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.findAll('[data-conflict-file]')).toHaveLength(0)
    const published = useMessagesStore(pinia).items.filter(item => item.text === failure.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-conflict-retry]').exists()).toBe(false)
    expect(published[0]?.action).toBeDefined()
    expect(wrapper.text()).not.toContain(failure.message)
    expect(wrapper.text()).not.toContain(CONFLICT_COPY.idle)
  })

  it('stays idle without a repository', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcConflictResolutionPanel, { props: { repoPath: null }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(commands.getMergeConflicts).not.toHaveBeenCalled()
    expect(wrapper.get('[data-conflict-idle]').text()).toBe(CONFLICT_COPY.idle)
  })
})
