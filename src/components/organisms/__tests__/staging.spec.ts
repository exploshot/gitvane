import { installLazyFileResponses, summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, assert, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick } from 'vue'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import { workingListScope } from '@/composables/useDiffTarget'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { STAGING_COPY, hunkControlLabel } from '@/constants/staging'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { DiffTarget } from '@/types/generated/bindings'

const { commands } = vi.hoisted(() => ({ commands: {
  stageFile: vi.fn(), unstageFile: vi.fn(), stageHunk: vi.fn(),
  unstageHunk: vi.fn(), discardHunk: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(),
  getDiffFileStats: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))
vi.mock('@/api/ownershipGaps', () => ({ getOwnershipGaps: vi.fn() }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.resetAllMocks()
  vi.mocked(getOwnershipGaps).mockResolvedValue({ state: 'available', since: 0,
    codeownersPath: 'CODEOWNERS', files: [], directories: [] })
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile) })

function setup(owned = false) {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  if (owned) { store.registerTab('owner'); store.activateTab('owner') }
  store.repoPath = '/repo'
  store.loadState = 'ready'
  store.status = { head: 'main', headSha: null, detached: false, entries: [
    { path: 'staged.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' },
    { path: 'unstaged.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' },
    { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  ] }
  store.diffLoadState = 'ready'
  store.diffFiles = structuredClone([diffFile])
  store.diffFileSummaries = summaries([diffFile])
  store.workingDiffPath = diffFile.newPath
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: store.status })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
  commands.discardHunk.mockResolvedValue({ status: 'ok', data: null })
  return { store, global: { plugins: [pinia], stubs: { teleport: true } } }
}

describe('NGG-80 staging surfaces', () => {
  it('NGG-1675 gives every hunk stage and discard control a name unique to its file and line range', async () => {
    const { store, global } = setup()
    const first = diffFile.hunks[0]!
    const second = { ...structuredClone(first), selection: { id: 'second-selection', lines: first.selection!.lines }, newStart: 40, oldStart: 40 }
    const candidatePath = diffFile.newPath
    assert(candidatePath !== null)
    const filePath: string = candidatePath
    store.diffFiles = structuredClone([{ ...diffFile, hunks: [first, second] }])
    const wrapper = mount(GcDiffViewer, { global })
    const controls = wrapper.findAll('[data-staging-verb="stage"], [data-staging-verb="discard"]')
    expect(controls.length).toBeGreaterThan(1)
    expect(controls).toHaveLength(4)
    const names = controls.map(control => control.attributes('aria-label')).filter((name): name is string => name !== null)
    expect(names).toHaveLength(controls.length)
    expect(new Set(names).size).toBe(controls.length)
    for (const name of names) expect(name).toContain(filePath)
    expect(names).toContain(hunkControlLabel(STAGING_COPY.stage, filePath, second))
    expect(names).toContain(hunkControlLabel(STAGING_COPY.discard, filePath, first))
  })

  it('NGG-1675 gives every unstage control a unique name for its file and hunk range', async () => {
    const { store, global } = setup()
    store.diffTarget = { kind: 'indexToHead' }
    const first = diffFile.hunks[0]!
    const second = { ...structuredClone(first), selection: { id: 'second-selection', lines: first.selection!.lines }, newStart: 40, oldStart: 40 }
    const candidatePath = diffFile.newPath
    assert(candidatePath !== null)
    const filePath: string = candidatePath
    store.diffFiles = structuredClone([{ ...diffFile, hunks: [first, second] }])
    const wrapper = mount(GcDiffViewer, { global })
    const controls = wrapper.findAll('[data-staging-verb="unstage"]')
    expect(controls.length).toBeGreaterThan(1)
    const names = controls.map(control => control.attributes('aria-label')).filter((name): name is string => name !== null)
    expect(names).toHaveLength(controls.length)
    expect(new Set(names).size).toBe(controls.length)
    for (const name of names) expect(name).toContain(filePath)
    expect(names).toContain(hunkControlLabel(STAGING_COPY.unstage, filePath, first))
    expect(names).toContain(hunkControlLabel(STAGING_COPY.unstage, filePath, second))
  })

  it('changes the action to selected lines and requires explicit confirmation before discarding them', async () => {
    const { global } = setup()
    const wrapper = mount(GcDiffViewer, { global })
    await wrapper.get('[data-line-selection="2"]').setValue(true)
    expect(wrapper.get('[data-staging-verb="stage"]').text()).toBe('Stage selected lines')
    await wrapper.get('[data-staging-verb="discard"]').trigger('click')
    expect(wrapper.get('[role="alertdialog"]').text()).toContain('1 line selected')
    expect(wrapper.get('[role="alertdialog"]').text()).not.toContain('1 lines selected')
    expect(commands.discardHunk).not.toHaveBeenCalled()
    await wrapper.get('[data-confirm-discard]').trigger('click')
    await flushPromises()
    expect(commands.discardHunk).toHaveBeenCalledWith('/repo', {
      id: 'opaque-selection', lines: { kind: 'lines', lineIndices: [2] },
    })
  })

  it.each(['stage', 'unstage'] as const)('dispatches %s for the selected file hunk only', async (verb) => {
    const { store, global } = setup()
    const second = { ...diffFile, oldPath: 'second.ts', newPath: 'second.ts', hunks: diffFile.hunks.map(hunk => ({ ...hunk, selection: { id: 'second-selection', lines: { kind: 'wholeHunk' as const } } })) }
    store.diffFileSummaries = summaries([diffFile, second])
    commands.getDiffFile.mockImplementation(async (_repo, _target, path) => ({ status: 'ok', data: path === 'second.ts' ? second : diffFile }))
    store.diffTarget = { kind: verb === 'stage' ? 'workdirToIndex' : 'indexToHead' }
    const mutate = vi.spyOn(store, 'mutateHunk').mockImplementation(async () => {})
    const wrapper = mount(GcDiffViewer, { global })
    await wrapper.get('[data-diff-file-select]').setValue('second.ts')
    await flushPromises()
    expect(wrapper.findAll('[data-staging-verb]').length).toBeGreaterThan(0)
    await wrapper.get(`[data-staging-verb="${verb}"]`).trigger('click')
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith('second-selection', verb, null, { kind: 'wholeHunk' })
  })

  it('keeps discard confirmation bound to the selected file when another file is opened', async () => {
    const { store, global } = setup()
    const second = { ...diffFile, oldPath: 'second.ts', newPath: 'second.ts', hunks: diffFile.hunks.map(hunk => ({ ...hunk, selection: { id: 'second-selection', lines: { kind: 'wholeHunk' as const } } })) }
    store.diffFileSummaries = summaries([diffFile, second])
    commands.getDiffFile.mockImplementation(async (_repo, _target, path) => ({ status: 'ok', data: path === 'second.ts' ? second : diffFile }))
    const wrapper = mount(GcDiffViewer, { global })
    await wrapper.get('[data-diff-file-select]').setValue('second.ts')
    await flushPromises()
    await wrapper.get('[data-staging-verb="discard"]').trigger('click')
    expect(wrapper.get('[role="alertdialog"]').text()).toContain('second.ts')
    await wrapper.get('[data-diff-file-select]').setValue('after.ts')
    await flushPromises()
    expect(wrapper.get('[role="alertdialog"]').text()).toContain('second.ts')
    expect(commands.discardHunk).not.toHaveBeenCalled()
    await wrapper.get('[data-confirm-discard]').trigger('click')
    await flushPromises()
    expect(commands.discardHunk).toHaveBeenCalledTimes(1)
    expect(commands.discardHunk).toHaveBeenCalledWith('/repo', { id: 'second-selection', lines: { kind: 'wholeHunk' as const } })
  })

  it('untracked and unstaged files offer stage; staged files offer unstage', async () => {
    const { store, global } = setup()
    const wrapper = mount(GcRepositoryStatusPanel, { global })
    const groups = wrapper.findAll('[data-status-group]')
    expect(groups.length).toBeGreaterThan(0)
    const status = store.status
    assert(status !== null)
    expect(groups).toHaveLength(status.entries.length)
    expect(wrapper.get('[data-status-group="untracked"]').findAll('[data-staging-verb]')).toHaveLength(1)
    expect(wrapper.get('[data-status-group="untracked"] [data-staging-verb]').attributes('data-staging-verb')).toBe('stage')
    expect(wrapper.get('[data-status-group="unstaged"] [data-staging-verb]').attributes('data-staging-verb')).toBe('stage')
    expect(wrapper.get('[data-status-group="staged"] [data-staging-verb]').attributes('data-staging-verb')).toBe('unstage')
    commands.stageFile.mockResolvedValue({ status: 'error', error: { code: 'staging', message: 'Locked' } })
    await wrapper.get('[data-status-group="untracked"] [data-staging-verb="stage"]').trigger('click')
    await flushPromises()
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(commands.stageFile).toHaveBeenCalledWith('/repo', 'new.ts')
    expect(useMessagesStore().items.at(-1)?.text).toBe('Locked')
    expect(useMessagesStore().items.filter(item => item.text === 'Locked')).toMatchObject([
      { failure: { code: 'staging' }, count: 1 },
    ])
    expect(wrapper.text()).not.toContain(REPOSITORY_STATUS_COPY.unavailable)
    expect(wrapper.text()).not.toContain('Locked')
    expect(store.status?.entries.length).toBeGreaterThan(0)
    expect(wrapper.get('[data-status-group="untracked"]').text()).toContain('new.ts')
  })

  it('stages all unstaged files and unstages all staged files through file mutations', async () => {
    const { store, global } = setup(true)
    const wrapper = mount(GcRepositoryStatusPanel, { global })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await wrapper.get('[data-stage-all]').trigger('click')
    await flushPromises()
    expect(mutate).toHaveBeenCalledWith('unstaged.ts', 'stage', 'owner', false, expect.any(Function))
    expect(mutate).toHaveBeenCalledWith('new.ts', 'stage', 'owner', false, expect.any(Function))
    await wrapper.get('[data-unstage-all]').trigger('click')
    await flushPromises()
    expect(mutate).toHaveBeenCalledWith('staged.ts', 'unstage', 'owner', false, expect.any(Function))
    expect(mutate).toHaveBeenCalledTimes(3)
    expect(wrapper.findAll('[data-staging-verb="stage"]').length).toBeGreaterThan(0)
  })

  it('publishes one bulk failure with both status and working changes panels mounted', async () => {
    const { store, global } = setup(true)
    commands.stageFile.mockResolvedValue({ status: 'error', error: { code: 'staging', message: 'Locked' } })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const target = { kind: 'workdirToIndex' } as const
    const panels = defineComponent({
      setup: () => () => h('div', [
        h(GcRepositoryStatusPanel),
        h(GcWorkingChangesLists, {
          repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [], stats: {}, selectedPath: null,
          loadedFor: workingListScope('/repo', target), target, query: '', revision: 1,
          stagingBatch: store.stagingBatch,
        }),
      ]),
    })
    const wrapper = mount(panels, { global })
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcWorkingChangesLists).exists()).toBe(true)
    await store.mutateFiles(['new.ts'], 'stage')
    await flushPromises()
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.filter(item => item.text === STAGING_COPY.failureDetail('new.ts', 'Locked'))).toMatchObject([
      { source: STAGING_COPY.staging, text: STAGING_COPY.failureDetail('new.ts', 'Locked'), count: 1 },
    ])
  })

  it.each<{ target: DiffTarget; verbs: string[] }>([
    { target: { kind: 'workdirToIndex' }, verbs: ['stage', 'discard'] },
    { target: { kind: 'indexToHead' }, verbs: ['unstage'] },
    { target: { kind: 'treeToTree', oldSha: 'old', newSha: 'new' }, verbs: [] },
  ])('offers only valid hunk verbs for $target.kind', ({ target, verbs }) => {
    const { store, global } = setup()
    store.diffTarget = target
    const wrapper = mount(GcDiffViewer, { global })
    expect(wrapper.findAll('article').length).toBeGreaterThan(0)
    const actions = wrapper.findAll('[data-staging-verb]')
    if (target.kind !== 'treeToTree') expect(actions.length).toBeGreaterThan(0)
    expect(actions.map((action) => action.attributes('data-staging-verb'))).toEqual(verbs)
  })

  it('confirmation names file and hunk, defaults to cancel, and cancellation sends zero IPC', async () => {
    const { global } = setup()
    const wrapper = mount(GcDiffViewer, { global })
    await wrapper.get('[data-staging-verb="discard"]').trigger('click')
    const dialog = wrapper.get('[role="alertdialog"]')
    expect(dialog.text()).toContain('after.ts')
    expect(dialog.text()).toContain('@@ -8,3 +8,3 @@')
    expect(dialog.get('[data-cancel-discard]').attributes('autofocus')).toBeDefined()
    expect(dialog.get('[data-confirm-discard]').attributes('autofocus')).toBeUndefined()
    expect(dialog.text()).toContain(STAGING_COPY.warning)
    expect(commands.discardHunk).not.toHaveBeenCalled()
    await dialog.get('[data-cancel-discard]').trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.discardHunk).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    const ipcMocks = Object.values(commands)
    expect(ipcMocks.length).toBeGreaterThan(0)
    expect(ipcMocks.every((command) => command.mock.calls.length === 0)).toBe(true)
    await wrapper.get('[data-staging-verb="discard"]').trigger('click')
    await wrapper.get('[data-confirm-discard]').trigger('click')
    await flushPromises()
    expect(commands.discardHunk).toHaveBeenCalledTimes(1)
    expect(commands.discardHunk).toHaveBeenCalledWith('/repo', { id: 'opaque-selection', lines: { kind: 'wholeHunk' as const } })
  })

  it('pending hunk disables both actions and failed mutation retains rendered content', async () => {
    let resolve!: (value: unknown) => void
    commands.stageHunk.mockReturnValue(new Promise((done) => { resolve = done }))
    const { store, global } = setup()
    const wrapper = mount(GcDiffViewer, { global })
    await wrapper.get('[data-staging-verb="stage"]').trigger('click')
    await nextTick()
    const actions = wrapper.findAll('[data-staging-verb]')
    expect(actions.length).toBeGreaterThan(0)
    expect(actions.every((action) => action.attributes('disabled') !== undefined)).toBe(true)
    await wrapper.get('[data-staging-verb="stage"]').trigger('click')
    expect(commands.stageHunk).toHaveBeenCalledTimes(1)
    resolve({ status: 'error', error: { code: 'staging', message: 'Stale hunk' } })
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text.includes('Stale hunk'))).toBe(true)
    expect(wrapper.get('article').text()).toContain('removed')
    expect(store.diffFiles.length).toBeGreaterThan(0)
  })

  it('uses Gc atomic components and design tokens without raw palette colours', () => {
    const paths = [
      '../GcDiffViewer.vue', '../GcRepositoryStatusPanel.vue',
      '../GcDiffHunk.vue', '../../molecules/GcWorkingTreeRow.vue',
    ]
    const sources = paths.map((path) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), 'utf8'))
    expect(sources.length).toBeGreaterThan(0)
    for (const source of sources) {
      const components = source.match(/<Gc[A-Z]\w*/g)
      expect(components?.length).toBeGreaterThan(0)
      const classes = source.match(/class="[^"]+"/g)
      expect(classes?.length).toBeGreaterThan(0)
      expect(source).not.toMatch(/#[\da-fA-F]{3,8}\b|(?:bg|text|border)-(?:neutral|emerald|red|slate|zinc)-\d/)
      expect(source).not.toContain('<style')
      expect(source).not.toMatch(/<!--|\/\//)
    }
    const molecules = sources.slice(2)
    expect(molecules.length).toBeGreaterThan(0)
    expect(molecules.every((source) => !source.includes('@/stores/') && !source.includes('@/composables/useRepository') && !/import\s*\{[^}]*commands[^}]*\}/.test(source))).toBe(true)
  })
})
