import { useMessagesStore } from '@/stores/messages'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import type { VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { Ref } from 'vue'

import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { DIFF_FILE_STATS } from '@/constants/diffFileStats'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { STAGING_COPY, WORKING_CHANGES_OVERSCAN_ROWS } from '@/constants/staging'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import type { WorkingComparison, WorkingListScope } from '@/constants/repositoryWorkbench'
import { workingListScope } from '@/composables/useDiffTarget'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import type { DiffFileSummary, IpcError, Result } from '@/types/generated/bindings'

const { listDiffFiles, getDiffFileStats, openWorkdirFile, revealWorkdirFile, refresh, viewport } = vi.hoisted(() => ({
  listDiffFiles: vi.fn(), getDiffFileStats: vi.fn(), openWorkdirFile: vi.fn(), revealWorkdirFile: vi.fn(),
  refresh: vi.fn(), viewport: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffFileStats, openWorkdirFile, revealWorkdirFile } }))
vi.mock('@/composables/useDiffStatsViewport', () => ({ useDiffStatsViewport: viewport }))

type Pending = { resolve: (value: Result<DiffFileSummary[], IpcError>) => void; reject: (reason: unknown) => void }
let pending: Pending[] = []
let wrappers: VueWrapper[] = []
const file = (path: string): DiffFileSummary => ({ oldPath: path, newPath: path, status: 'modified', identity: `content:${path}` })
const groupSelector = (comparison: WorkingComparison) => `[data-comparison="${comparison}"]`

function create() {
  const pinia = createPinia()
  setActivePinia(pinia)
  vi.spyOn(useRepositoryStore(pinia), 'listDiffFiles').mockImplementation(listDiffFiles)
  const wrapper = mount(GcWorkingChangesLists, { props: {
    repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [file('active.ts')],
    stats: { 'active.ts': { kind: 'ready', path: 'active.ts', additions: 9, deletions: 2, binary: false } },
    selectedPath: 'active.ts', loadedFor: workingListScope('/repo', { kind: 'workdirToIndex' }), target: { kind: 'workdirToIndex' }, query: '', revision: 1,
  }, global: { plugins: [pinia] } })
  wrappers.push(wrapper)
  return wrapper
}
async function resolve(index: number, entries: DiffFileSummary[]) {
  pending[index].resolve({ status: 'ok', data: entries })
  await flushPromises()
}
function rows(wrapper: VueWrapper, comparison: WorkingComparison) {
  return wrapper.get(groupSelector(comparison)).findAll('[data-commit-file-row]')
}

beforeEach(() => {
  vi.useFakeTimers()
  pending = []; wrappers = []
  listDiffFiles.mockReset(); getDiffFileStats.mockReset(); refresh.mockReset(); viewport.mockReset()
  openWorkdirFile.mockReset(); revealWorkdirFile.mockReset()
  viewport.mockImplementation(() => ({ refresh }))
  listDiffFiles.mockImplementation(() => new Promise<Result<DiffFileSummary[], IpcError>>((resolve, reject) => pending.push({ resolve, reject })))
  getDiffFileStats.mockImplementation(async (_path: string, _target: unknown, paths: string[]) => ({ status: 'ok', data: paths.map(path => ({ kind: 'ready', path, additions: 3, deletions: 1, binary: false })) }))
})
afterEach(async () => {
  for (const wrapper of wrappers) wrapper.unmount()
  for (const request of pending) request.resolve({ status: 'ok', data: [] })
  await flushPromises()
  await vi.runAllTimersAsync()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

function contextMenuItems(): HTMLButtonElement[] {
  const panels = document.body.querySelectorAll('[data-ui="context-menu"]')
  const panel = panels[panels.length - 1]
  return panel === undefined ? [] : [...panel.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
}

describe('working changes groups', () => {
  it.each(['repository_not_in_session', 'diff'] as const)('publishes peer comparison failures by typed code: %s', async code => {
    create()
    pending[0].resolve({ status: 'error', error: { code, message: 'Changes failed' } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === 'Changes failed'))
      .toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === 'Changes failed')?.failure?.code).toBe(code)
  })
  it('tracks one peer comparison load without inline loading copy', async () => {
    const wrapper = create()
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.filter(task => task.subject === WORKBENCH_COPY.loading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.loading)
    await resolve(0, [])
    expect(tasks.tasks.filter(task => task.subject === WORKBENCH_COPY.loading)).toHaveLength(0)
  })

  it.each(['returned', 'rejected'] as const)('leaves an unfilled peer list unsettled after a superseded %s result', async outcome => {
    const wrapper = create()
    const reason: IpcError = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older file list was superseded' }
    expect(pending).toHaveLength(1)
    if (outcome === 'returned') pending[0].resolve({ status: 'error', error: reason })
    else pending[0].reject(reason)
    await flushPromises()
    const peer = wrapper.get(groupSelector('indexToHead'))
    expect(peer.get('.changes-disclosure').attributes('aria-busy')).toBe('true')
    expect(peer.find('[data-changes-empty]').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    await wrapper.setProps({ revision: 2 })
    expect(pending).toHaveLength(2)
    await resolve(1, [])
    expect(peer.get('.changes-disclosure').attributes('aria-busy')).not.toBe('true')
    expect(peer.get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.stagedEmpty)
  })

  it('retains loaded peer rows while a superseded refresh stays unsettled', async () => {
    const wrapper = create()
    await resolve(0, [file('peer.ts')])
    await wrapper.setProps({ revision: 2 })
    expect(pending).toHaveLength(2)
    pending[1].resolve({ status: 'error', error: {
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older file list was superseded',
    } })
    await flushPromises()
    const peer = wrapper.get(groupSelector('indexToHead'))
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
    expect(peer.get('.changes-disclosure').attributes('aria-busy')).toBe('true')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('bounds mounted file rows and menus while scrolling and filtering both groups', async () => {
    const viewportHeight = COMMIT_ROW_HEIGHT_PX * 10
    const populationSize = 2_000
    const maxMounted = Math.ceil(viewportHeight / COMMIT_ROW_HEIGHT_PX) + 1 + WORKING_CHANGES_OVERSCAN_ROWS * 2
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(viewportHeight)
    const wrapper = create()
    const active = Array.from({ length: populationSize }, (_, index) => file(`active-${index}.ts`))
    const peer = Array.from({ length: populationSize }, (_, index) => file(`peer-${index}.ts`))
    await wrapper.setProps({ entries: active, selectedPath: active[populationSize - 1].newPath })
    await resolve(0, peer)
    const activeList = wrapper.get<HTMLElement>(`${groupSelector('workdirToIndex')} .changes-files`)
    const peerList = wrapper.get<HTMLElement>(`${groupSelector('indexToHead')} .changes-files`)
    for (const comparison of ['workdirToIndex', 'indexToHead'] as const) {
      const mounted = rows(wrapper, comparison)
      expect(mounted.length).toBeGreaterThan(0)
      expect(mounted.length).toBeLessThanOrEqual(maxMounted)
      expect(mounted.length).toBeLessThan(populationSize)
    }
    expect(wrapper.findAllComponents(GcContextMenu)).toHaveLength(rows(wrapper, 'workdirToIndex').length + rows(wrapper, 'indexToHead').length)
    for (const [list, comparison, prefix] of [[activeList, 'workdirToIndex', 'active'], [peerList, 'indexToHead', 'peer']] as const) {
      list.element.scrollTop = (populationSize - 10) * COMMIT_ROW_HEIGHT_PX
      await list.trigger('scroll')
      const mounted = rows(wrapper, comparison)
      expect(mounted.length).toBeGreaterThan(0)
      expect(mounted.length).toBeLessThanOrEqual(maxMounted)
      expect(mounted.some(row => row.attributes('data-commit-file-path') === `${prefix}-${populationSize - 1}.ts`)).toBe(true)
    }
    await wrapper.setProps({ query: 'active-1999' })
    expect(rows(wrapper, 'workdirToIndex').map(row => row.attributes('data-commit-file-path'))).toEqual(['active-1999.ts'])
    expect(rows(wrapper, 'indexToHead')).toHaveLength(0)
    await rows(wrapper, 'workdirToIndex')[0].trigger('click')
    expect(wrapper.emitted('select')).toEqual([['active-1999.ts', 'workdirToIndex']])
  })

  it('renders active rows immediately, reads only the peer, and emits its comparison without changing selection', async () => {
    const wrapper = create()
    await wrapper.setProps({ activeUpdating: new Set(['active.ts']) })
    expect(rows(wrapper, 'workdirToIndex')[0].find('[data-diff-counts-updating]').exists()).toBe(true)
    expect(pending).toHaveLength(1)
    expect(listDiffFiles).toHaveBeenCalledWith('/repo', { kind: 'indexToHead' }, expect.any(Function))
    expect(listDiffFiles.mock.calls[0]?.[2]()).toBe(true)
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(1)
    expect(rows(wrapper, 'workdirToIndex')[0].get('[data-diff-additions]').text()).toBe('+9')
    expect(rows(wrapper, 'indexToHead')).toHaveLength(0)
    await resolve(0, [file('active.ts'), file('staged.ts')])
    expect(rows(wrapper, 'indexToHead')).toHaveLength(2)
    await rows(wrapper, 'indexToHead')[0].trigger('click')
    expect(wrapper.emitted('select')).toEqual([['active.ts', 'indexToHead']])
    expect(wrapper.findAll('[data-selected="true"]')).toHaveLength(1)
    expect(rows(wrapper, 'workdirToIndex')[0].attributes('data-selected')).toBe('true')
    await vi.runAllTimersAsync()
    expect(getDiffFileStats).toHaveBeenCalledTimes(1)
    expect(getDiffFileStats).toHaveBeenCalledWith('/repo', { kind: 'indexToHead' }, ['active.ts', 'staged.ts'])
  })

  it('mutates once per activation and stages the row from the plus shortcut', async () => {
    const wrapper = create()
    await wrapper.setProps({ stagingEnabled: true })
    const action = wrapper.get('[data-staging-verb="stage"]')
    expect(action.attributes('disabled')).toBeUndefined()
    await action.trigger('click')
    await action.trigger('keydown', { key: 'Enter' })
    expect(wrapper.emitted('mutateFile')).toEqual([['active.ts', 'stage']])
    await wrapper.get('.changes-file-action-row').trigger('keydown', { key: '+' })
    expect(wrapper.emitted('mutateFile')).toEqual([['active.ts', 'stage'], ['active.ts', 'stage']])
  })

  it('uses working-tree wording and disables both bulk actions on a clean tree', async () => {
    const wrapper = create()
    await wrapper.setProps({ entries: [], selectedPath: null, stagingEnabled: true, mutateFiles: vi.fn(async () => undefined) })
    await resolve(0, [])
    const expected = [
      { comparison: 'workdirToIndex', action: '[data-stage-all]', empty: WORKBENCH_COPY.unstagedEmpty },
      { comparison: 'indexToHead', action: '[data-unstage-all]', empty: WORKBENCH_COPY.stagedEmpty },
    ] as const
    expect(wrapper.findAll('[data-comparison]')).toHaveLength(expected.length)
    for (const { comparison, action, empty } of expected) {
      const group = wrapper.get(groupSelector(comparison))
      expect(rows(wrapper, comparison)).toHaveLength(0)
      expect(group.get('[data-changes-empty]').text()).toBe(empty)
      expect(group.get(action).attributes('disabled')).toBeDefined()
    }
    await wrapper.setProps({ entries: [file('active.ts')] })
    expect(wrapper.get('[data-stage-all]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-unstage-all]').attributes('disabled')).toBeDefined()
  })

  it('keeps side-panel bulk actions in the group headers and file actions out of row flow', async () => {
    const wrapper = create()
    await wrapper.setProps({ stagingEnabled: true })
    const unstaged = wrapper.get(groupSelector('workdirToIndex'))
    const staged = wrapper.get(groupSelector('indexToHead'))
    expect(unstaged.get('[data-stage-all]').classes()).toContain('changes-bulk-action-stage')
    expect(staged.get('[data-unstage-all]').classes()).toContain('changes-bulk-action-unstage')
    expect(unstaged.get('[data-stage-all]').element.closest('.changes-heading')).not.toBeNull()
    expect(unstaged.getComponent(GcSectionHeader).props('variant')).toBe('eyebrow')
    expect(staged.getComponent(GcSectionHeader).props('variant')).toBe('eyebrow')
    expect(unstaged.get('[data-section-count]').text()).toBe('1')
    const actionRow = unstaged.get('.changes-file-action-row')
    expect(actionRow.findAll('[data-commit-file-row]')).toHaveLength(1)
    expect(actionRow.get('[data-commit-file-row]').find('[data-staging-verb]').exists()).toBe(false)
    expect(actionRow.get('[data-staging-verb]').attributes('data-staging-verb')).toBe('stage')
    expect(actionRow.get('.changes-file-action').classes()).toContain('changes-file-action-stage')
  })

  it.each([
    { comparison: 'workdirToIndex', action: '[data-stage-all]', verb: 'stage' },
    { comparison: 'indexToHead', action: '[data-unstage-all]', verb: 'unstage' },
  ] as const)('keeps $comparison expanded when its bulk action is activated by keyboard', async ({ comparison, action, verb }) => {
    const wrapper = create()
    const mutateFiles = vi.fn().mockResolvedValue(undefined)
    await wrapper.setProps({ stagingEnabled: true, mutateFiles })
    await resolve(0, [file('staged.ts')])
    const group = wrapper.get(groupSelector(comparison))
    const heading = group.get('.changes-disclosure')
    const bulkAction = group.get(action)
    const path = comparison === 'workdirToIndex' ? 'active.ts' : 'staged.ts'

    for (const key of ['Enter', ' ']) {
      await bulkAction.trigger('keydown', { key })
      await bulkAction.trigger('click')
      expect(mutateFiles).toHaveBeenLastCalledWith([path], verb)
      expect(heading.attributes('aria-expanded')).toBe('true')
      expect(group.get<HTMLElement>('.changes-files').element.style.display).not.toBe('none')
    }
    expect(mutateFiles).toHaveBeenCalledTimes(2)

    expect(heading.element.tagName).toBe('BUTTON')
    await heading.trigger('click')
    expect(heading.attributes('aria-expanded')).toBe('false')
  })

  it.each([
    { comparison: 'workdirToIndex', action: '[data-stage-all]', verb: 'stage', label: STAGING_COPY.stageFiltered },
    { comparison: 'indexToHead', action: '[data-unstage-all]', verb: 'unstage', label: STAGING_COPY.unstageFiltered },
  ] as const)('delegates only filtered $comparison paths to the owned batch', async ({ comparison, action, verb, label }) => {
    const wrapper = create()
    const mutateFiles = vi.fn().mockResolvedValue(undefined)
    await wrapper.setProps({ stagingEnabled: true, mutateFiles, entries: [file('match.ts'), file('hidden.ts')] })
    await resolve(0, [file('match.ts'), file('hidden.ts')])
    expect(rows(wrapper, comparison)).toHaveLength(2)
    await wrapper.setProps({ query: 'match.ts' })
    expect(rows(wrapper, comparison)).toHaveLength(1)
    expect(wrapper.get(action).text()).toBe(label)
    await wrapper.get(action).trigger('click')
    expect(mutateFiles).toHaveBeenCalledTimes(1)
    expect(mutateFiles).toHaveBeenCalledWith(['match.ts'], verb)
    expect(wrapper.emitted('mutateFile')).toBeUndefined()
  })

  it('retains row identity and counts during revision refresh and discards out-of-order results', async () => {
    const wrapper = create()
    await resolve(0, [file('peer.ts')])
    await vi.runAllTimersAsync()
    const previousRow = rows(wrapper, 'indexToHead')[0].element
    expect(rows(wrapper, 'indexToHead')[0].get('[data-diff-additions]').text()).toBe('+3')
    await wrapper.setProps({ revision: 2 })
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
    expect(rows(wrapper, 'indexToHead')[0].element).toBe(previousRow)
    expect(rows(wrapper, 'indexToHead')[0].get('[data-diff-additions]').text()).toBe('+3')
    expect(rows(wrapper, 'indexToHead')[0].find('[data-diff-counts-updating]').exists()).toBe(true)
    await wrapper.setProps({ revision: 3 })
    expect(pending).toHaveLength(3)
    await resolve(2, [file('peer.ts'), file('fresh.ts')])
    await resolve(1, [file('stale.ts')])
    expect(rows(wrapper, 'indexToHead')).toHaveLength(2)
    expect(rows(wrapper, 'indexToHead')[0].element).toBe(previousRow)
    expect(rows(wrapper, 'indexToHead')[0].find('[data-diff-counts-updating]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('stale.ts')
    expect(wrapper.emitted('select')).toBeUndefined()
    await vi.runAllTimersAsync()
    expect(getDiffFileStats).toHaveBeenCalledTimes(2)
    expect(getDiffFileStats).toHaveBeenLastCalledWith('/repo', { kind: 'indexToHead' }, ['fresh.ts'])
  })

  it('clears peer scope on repository and comparison changes and ignores both old requests', async () => {
    const wrapper = create()
    expect(listDiffFiles).toHaveBeenNthCalledWith(1, '/repo', { kind: 'indexToHead' }, expect.any(Function))
    expect(listDiffFiles.mock.calls[0]?.[2]()).toBe(true)
    await wrapper.setProps({ repoPath: '/other', entries: [file('other.ts')], stats: {} })
    expect(listDiffFiles.mock.calls[0]?.[2]()).toBe(false)
    expect(listDiffFiles).toHaveBeenNthCalledWith(2, '/other', { kind: 'indexToHead' }, expect.any(Function))
    expect(listDiffFiles.mock.calls[1]?.[2]()).toBe(true)
    await wrapper.setProps({ activeComparison: 'indexToHead', entries: [file('staged-current.ts')] })
    expect(listDiffFiles.mock.calls[1]?.[2]()).toBe(false)
    expect(listDiffFiles).toHaveBeenNthCalledWith(3, '/other', { kind: 'workdirToIndex' }, expect.any(Function))
    expect(listDiffFiles.mock.calls[2]?.[2]()).toBe(true)
    expect(pending).toHaveLength(3)
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(0)
    await resolve(0, [file('wrong-repo.ts')])
    await resolve(1, [file('wrong-comparison.ts')])
    await resolve(2, [file('unstaged-current.ts')])
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(1)
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
    expect(wrapper.text()).toContain('unstaged-current.ts')
    expect(wrapper.text()).not.toContain('wrong-')
    expect(listDiffFiles).toHaveBeenLastCalledWith('/other', { kind: 'workdirToIndex' }, expect.any(Function))
  })

  it('filters old and new names across both groups and collapses each independently', async () => {
    const wrapper = create()
    await resolve(0, [{ oldPath: 'legacy.ts', newPath: 'renamed.ts', status: 'renamed' }, file('other.ts')])
    await wrapper.setProps({ query: 'legacy' })
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(0)
    expect(wrapper.get('[role="status"]').text()).toBe('1 of 3 files')
    await wrapper.get('[data-file-search]').setValue('active')
    expect(wrapper.emitted('update:query')).toEqual([['active']])
    const staged = wrapper.get<HTMLElement>(`${groupSelector('indexToHead')} .changes-files`)
    const unstaged = wrapper.get<HTMLElement>(`${groupSelector('workdirToIndex')} .changes-files`)
    const stagedHeading = wrapper.get(`${groupSelector('indexToHead')} .changes-disclosure`)
    const unstagedHeading = wrapper.get(`${groupSelector('workdirToIndex')} .changes-disclosure`)
    expect(stagedHeading.attributes('aria-expanded')).toBe('true')
    expect(unstagedHeading.attributes('aria-expanded')).toBe('true')
    await stagedHeading.trigger('click')
    expect(staged.element.style.display).toBe('none')
    expect(stagedHeading.attributes('aria-expanded')).toBe('false')
    expect(unstaged.element.style.display).not.toBe('none')
    expect(unstagedHeading.attributes('aria-expanded')).toBe('true')
    await unstagedHeading.trigger('click')
    expect(unstaged.element.style.display).toBe('none')
    expect(unstagedHeading.attributes('aria-expanded')).toBe('false')
    expect(staged.element.style.display).toBe('none')
    await stagedHeading.trigger('click')
    expect(staged.element.style.display).not.toBe('none')
    expect(stagedHeading.attributes('aria-expanded')).toBe('true')
    expect(unstaged.element.style.display).toBe('none')
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('opens a working file through the validating IPC command and surfaces its refusal', async () => {
    const refusal: IpcError = { code: 'validation', message: 'Outside the working directory' }
    openWorkdirFile.mockResolvedValue({ status: 'error', error: refusal })
    const wrapper = create()
    await resolve(0, [])
    await wrapper.get(`${groupSelector('workdirToIndex')} .changes-file-action-row`).trigger('contextmenu')
    const items = contextMenuItems()
    expect(items.length).toBeGreaterThan(0)
    const openItem = items.find(item => item.textContent === CONTEXT_MENU_COPY.labels.openInDefaultProgram)
    expect(openItem).toBeDefined()
    openItem?.click()
    await flushPromises()
    expect(openWorkdirFile).toHaveBeenCalledTimes(1)
    expect(openWorkdirFile).toHaveBeenCalledWith('/repo', 'active.ts')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text === refusal.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('keeps valid peer rows on refresh failure and exposes invalid data and retry', async () => {
    const wrapper = create()
    await resolve(0, [file('peer.ts')])
    await wrapper.setProps({ revision: 2 })
    await resolve(1, [file('duplicate.ts'), file('duplicate.ts')])
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes('invalid diff data'))).toBe(true)
    expect(wrapper.find('.changes-error button').exists()).toBe(false)
    const failure = useMessagesStore().items.find(item => item.text.includes('invalid diff data'))
    expect(failure?.action).toBeDefined()
    await useMessagesStore().act(failure!.id)
    expect(pending).toHaveLength(3)
    pending[2].resolve({ status: 'error', error: { code: 'git', message: 'Worktree is locked' } })
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes('Worktree is locked'))).toBe(true)
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(1)
    expect(rows(wrapper, 'indexToHead')).toHaveLength(1)
  })

  it('prioritizes visible peer paths while retaining the shared bounded count scheduler', async () => {
    const wrapper = create()
    const population = Array.from({ length: DIFF_FILE_STATS.batchSize * 3 }, (_, index) => file(`peer-${index}.ts`))
    await resolve(0, population)
    expect(rows(wrapper, 'indexToHead').length).toBeGreaterThan(0)
    expect(rows(wrapper, 'indexToHead').length).toBeLessThan(population.length)
    expect(wrapper.findAll('.changes-group')).toHaveLength(2)
    expect(viewport).toHaveBeenCalledTimes(2)
    const peerContainer = viewport.mock.calls[0][0] as Ref<HTMLElement | null>
    const activeContainer = viewport.mock.calls[1][0] as Ref<HTMLElement | null>
    expect(peerContainer.value).toBe(wrapper.get(`${groupSelector('indexToHead')} .changes-files`).element)
    expect(activeContainer.value).toBe(wrapper.get(`${groupSelector('workdirToIndex')} .changes-files`).element)
    const prioritizeActive = viewport.mock.calls[1][1] as (paths: string[]) => void
    prioritizeActive(['active.ts'])
    expect(wrapper.emitted('prioritize')).toEqual([[['active.ts']]])
    const prioritize = viewport.mock.calls[0][1] as (paths: string[]) => void
    const lastPath = population[population.length - 1].newPath!
    prioritize([lastPath])
    await vi.runAllTimersAsync()
    expect(getDiffFileStats.mock.calls).toHaveLength(3)
    expect(getDiffFileStats.mock.calls[0][2][0]).toBe(lastPath)
    expect(getDiffFileStats.mock.calls.flatMap(call => call[2])).toHaveLength(population.length)
    expect(getDiffFileStats.mock.calls.every(call => call[2].length <= DIFF_FILE_STATS.batchSize)).toBe(true)
    expect(refresh).toHaveBeenCalled()
  })
})

const loadedFor = (repoPath: string, comparison: WorkingComparison = 'workdirToIndex'): WorkingListScope => workingListScope(repoPath, { kind: comparison })

describe('background refresh', () => {
  it('keeps loading groups empty until the owning store records a load', async () => {
    const pinia = createPinia()
    vi.spyOn(useRepositoryStore(pinia), 'listDiffFiles').mockImplementation(listDiffFiles)
    const wrapper = mount(GcWorkingChangesLists, { props: {
      repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [], stats: {},
      selectedPath: null, loadedFor: null, target: { kind: 'workdirToIndex' }, query: '', revision: 1,
    }, global: { plugins: [pinia] } })
    wrappers.push(wrapper)
    const unstaged = () => wrapper.get(groupSelector('workdirToIndex'))
    const staged = () => wrapper.get(groupSelector('indexToHead'))
    expect(unstaged().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(staged().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged().get('.changes-disclosure').attributes('aria-busy')).toBe('true')
    await resolve(0, [])
    await wrapper.setProps({ loadedFor: loadedFor('/repo') })
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)
    expect(staged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.stagedEmpty)

    await wrapper.setProps({ revision: 2 })
    expect(pending).toHaveLength(2)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)
    expect(staged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.stagedEmpty)
    expect(unstaged().get('.changes-disclosure').attributes('aria-busy')).not.toBe('true')
    expect(staged().get('.changes-disclosure').attributes('aria-busy')).not.toBe('true')
    const expanded = wrapper.findAll('.changes-disclosure').map(button => button.attributes('aria-expanded'))
    expect(expanded).toEqual(['false', 'false'])
    expect(unstaged().classes()).toContain('collapsed')
    expect(staged().classes()).toContain('collapsed')

    await resolve(1, [file('staged.ts')])
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.loading)
    expect(rows(wrapper, 'indexToHead').map(row => row.text()).join(' ')).toContain('staged.ts')
  })

  it('keeps loaded rows while the active list reloads in the background', async () => {
    const wrapper = create()
    await resolve(0, [])
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(1)
    await wrapper.setProps({ entries: [file('active.ts')], revision: 2 })
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.loading)
    expect(rows(wrapper, 'workdirToIndex')).toHaveLength(1)
  })
})

describe('loaded scope from the owning store', () => {
  it('shows a remounted list whose store already loaded it without a placeholder', async () => {
    const first = create()
    await resolve(0, [])
    first.unmount()
    wrappers = wrappers.filter(wrapper => wrapper !== first)
    const remounted = mount(GcWorkingChangesLists, { props: {
      repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [], stats: {},
      selectedPath: null, loadedFor: loadedFor('/repo'), target: { kind: 'workdirToIndex' }, query: '', revision: 1,
    }, global: { plugins: [createPinia()] } })
    wrappers.push(remounted)
    const unstaged = remounted.get(groupSelector('workdirToIndex'))
    expect(unstaged.text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged.get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)
    expect(unstaged.get('.changes-disclosure').attributes('aria-busy')).not.toBe('true')
  })

  it('keeps the placeholder after a repository switch until the store records a load for it', async () => {
    const wrapper = create()
    await resolve(0, [])
    const unstaged = () => wrapper.get(groupSelector('workdirToIndex'))
    await wrapper.setProps({ entries: [] })
    expect(unstaged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)

    await wrapper.setProps({ repoPath: '/other', entries: [] })
    expect(unstaged().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged().find('[data-changes-empty]').exists()).toBe(false)
    expect(unstaged().get('.changes-disclosure').attributes('aria-busy')).toBe('true')

    await wrapper.setProps({ loadedFor: loadedFor('/other') })
    expect(unstaged().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(unstaged().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)

    await wrapper.setProps({ activeComparison: 'indexToHead', target: { kind: 'indexToHead' } })
    expect(wrapper.get(groupSelector('indexToHead')).text()).not.toContain(WORKBENCH_COPY.loading)
  })
})

describe('loaded scope for non-working diff targets', () => {
  const sha = 'c'.repeat(40)
  const other = 'd'.repeat(40)
  it.each([
    { name: 'treeToWorkdir', target: { kind: 'treeToWorkdir', sha }, stale: { kind: 'treeToWorkdir', sha: other } },
    { name: 'treeToTree', target: { kind: 'treeToTree', oldSha: other, newSha: sha }, stale: { kind: 'treeToTree', oldSha: sha, newSha: other } },
  ] as const)('settles once the store records a load for the current $name target', async ({ target, stale }) => {
    const wrapper = mount(GcWorkingChangesLists, { props: {
      repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [], stats: {},
      selectedPath: null, loadedFor: workingListScope('/repo', stale), target, query: '', revision: 1,
    }, global: { plugins: [createPinia()] } })
    wrappers.push(wrapper)
    const active = () => wrapper.get(groupSelector('workdirToIndex'))
    expect(active().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(active().get('.changes-disclosure').attributes('aria-busy')).toBe('true')
    await wrapper.setProps({ loadedFor: workingListScope('/repo', target) })
    expect(active().text()).not.toContain(WORKBENCH_COPY.loading)
    expect(active().get('.changes-disclosure').attributes('aria-busy')).not.toBe('true')
    expect(active().get('[data-changes-empty]').text()).toBe(WORKBENCH_COPY.unstagedEmpty)
  })
})
