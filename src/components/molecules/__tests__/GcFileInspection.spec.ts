import { useMessagesStore } from '@/stores/messages'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import GcFileInspection from '@/components/organisms/GcFileInspection.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useFileInspectionStore } from '@/stores/fileInspection'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'

const commands = vi.hoisted(() => ({
  getFileHistory: vi.fn(),
  getFileBlame: vi.fn(),
  getDiffFile: vi.fn(),
  issueJobSequence: vi.fn(),
  cancelJob: vi.fn(),
  getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const selected = { repoPath: '/repo', path: 'new.txt', revision: 'revision' }

describe('GcFileInspection', () => {
  afterEach(() => vi.useRealTimers())
  beforeEach(() => {
    vi.clearAllMocks()
    setActivePinia(createPinia())
    let sequence = 0
    commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
    commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
    commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
    } }))
  })

  it('publishes a failed history operation from its owning store exactly once', async () => {
    commands.getFileHistory.mockResolvedValue({ status: 'error', error: { message: 'history failed' } })
    const read = useFileInspectionStore().readHistory(selected.repoPath, selected.path, selected.revision)
    expect(await read.result).toEqual({ kind: 'failed', message: 'history failed' })
    expect(commands.getFileHistory).toHaveBeenCalledWith(selected.repoPath, selected.path, selected.revision)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe('history failed')
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('retries the failed history unit and resolves its message on success', async () => {
    commands.getFileHistory.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'history failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: [] })
    const read = useFileInspectionStore().readHistory(selected.repoPath, selected.path, selected.revision)
    expect(await read.result).toEqual({ kind: 'failed', message: 'history failed' })
    const failure = useBackgroundTasksStore().failures[0]
    const message = useMessagesStore().items[0]
    expect(failure).toBeDefined()
    expect(message?.action).toBeDefined()
    await useMessagesStore().act(message!.id)
    await flushPromises()
    expect(commands.getFileHistory).toHaveBeenCalledTimes(2)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('renders recovered history after the message retry action', async () => {
    const entry = { sha: '1234567890', path: 'new.txt', previousPath: null,
      parentSha: null, summary: 'restored history', timestamp: 100 }
    commands.getFileHistory.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'history failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: [entry] })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    const message = useMessagesStore().items[0]
    expect(message?.action).toBeDefined()
    await useMessagesStore().act(message!.id)
    await flushPromises()
    expect(commands.getFileHistory).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain(entry.summary)
    expect(wrapper.text()).not.toContain('history failed')
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retries a transient history busy response before publishing a failure', async () => {
    const busy = { code: 'repository_scope_busy', message: 'Repository busy' }
    commands.getFileHistory.mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValueOnce({ status: 'ok', data: [] })
    const read = useFileInspectionStore().readHistory(selected.repoPath, selected.path, selected.revision)
    expect(await read.result).toEqual({ kind: 'ready', data: [] })
    expect(commands.getFileHistory).toHaveBeenCalledTimes(2)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps file history pending through busy responses beyond the old bound', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const busy = { code: 'repository_scope_busy', message: 'Repository busy' }
    const entry = { sha: '1234567890', path: 'new.txt', previousPath: null,
      parentSha: null, summary: 'recovered history', timestamp: 100 }
    const busyResponses = TRANSIENT_READ_RETRY.attempts * 2
    commands.getFileHistory.mockImplementation(async () => commands.getFileHistory.mock.calls.length > busyResponses
      ? { status: 'ok', data: [entry] } : { status: 'error', error: busy })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
    for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    }
    await flushPromises()
    expect(commands.getFileHistory).toHaveBeenCalledTimes(busyResponses + 1)
    expect(wrapper.text()).toContain(entry.summary)
    expect(wrapper.text()).not.toContain(busy.message)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('opens a rename history entry using its commit and historical path', async () => {
    commands.getFileHistory.mockResolvedValue({ status: 'ok', data: [{
      sha: '1234567890', path: 'old.txt', previousPath: null,
      parentSha: null, summary: 'created', timestamp: 100,
    }] })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: { hunks: [] } })
    const wrapper = mount(GcFileInspection, { props: selected, global: { stubs: { GcCommitDiffPreview: true } } })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    expect(commands.getFileHistory).toHaveBeenCalledWith('/repo', 'new.txt', 'revision')
    await wrapper.findAll('button').find(button => button.text() === 'created')?.trigger('click')
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledWith('/repo', { kind: 'emptyTreeToTree', newSha: '1234567890' }, 'old.txt', null)
  })

  it('opens blame at a line parent and navigates to its commit', async () => {
    commands.getFileBlame.mockResolvedValue({ status: 'ok', data: {
      revision: 'revision', path: 'new.txt', lines: [{ number: 1, content: 'line', sha: '1234567890',
        originalPath: 'new.txt', originalLine: 1, timestamp: 100, summary: 'changed', parentSha: 'parent', parentPath: 'old.txt' }],
    } })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === '12345678')?.trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([['1234567890']])
    await wrapper.findAll('button').find(button => button.text() === 'Blame before this change')?.trigger('click')
    await flushPromises()
    expect(commands.getFileBlame).toHaveBeenLastCalledWith('/repo', 'old.txt', 'parent',
      expect.objectContaining({ queryKey: expect.stringMatching(/^file-blame-/), sequence: 2 }))
  })

  it('keeps native titles off the blame tooltip trigger and its button ancestors', async () => {
    commands.getFileBlame.mockResolvedValue({ status: 'ok', data: {
      revision: 'revision', path: 'new.txt', lines: [{ number: 1, content: 'line', sha: '1234567890',
        originalPath: 'new.txt', originalLine: 1, timestamp: 100, summary: 'changed', parentSha: null, parentPath: null }],
    } })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    await flushPromises()
    const button = wrapper.findAll('button').find(candidate => candidate.text() === '12345678')
    expect(button).toBeDefined()
    if (button === undefined) return
    const trigger = button.findComponent(GcTooltip).get('span').element
    let ancestor: Element | null = trigger
    while (ancestor !== null && ancestor !== button.element) {
      expect(ancestor.hasAttribute('title')).toBe(false)
      ancestor = ancestor.parentElement
    }
    expect(ancestor).toBe(button.element)
    expect(button.element.hasAttribute('title')).toBe(false)
  })

  it('shows an unavailable state when the repository disappears', async () => {
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.setProps({ repoPath: null })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text === 'File inspection is unavailable.')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain('File inspection is unavailable.')
    expect(commands.getFileBlame).not.toHaveBeenCalled()
  })

  it('publishes a failed history read once without an inline error', async () => {
    commands.getFileHistory.mockResolvedValue({ status: 'error', error: { message: 'history failed' } })
    const read = vi.spyOn(useFileInspectionStore(), 'readHistory')
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    expect(read).toHaveBeenCalledOnce()
    expect(read).toHaveBeenCalledWith(selected.repoPath, selected.path, selected.revision)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('history failed')
    expect(useToastStore().items).toHaveLength(0)
    const published = useMessagesStore().items.filter(item => item.text === 'history failed')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('discards a history response after the repository changes', async () => {
    let finish: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    const tasks = useBackgroundTasksStore()
    const activeTask = tasks.tasks[0]?.id
    const settle = vi.spyOn(tasks, 'settle')
    const abandon = vi.spyOn(tasks, 'abandon')
    await wrapper.setProps({ repoPath: '/another' })
    expect(abandon).toHaveBeenCalledWith(activeTask)
    expect(settle).not.toHaveBeenCalled()
    expect(tasks.tasks).toHaveLength(0)
    finish({ status: 'ok', data: [{ sha: '1234567890', path: 'old.txt', summary: 'stale', timestamp: 100 }] })
    await flushPromises()
    expect(wrapper.text()).not.toContain('stale')
  })

  it('keeps the newer read tracked when an older mode completes late', async () => {
    let finishHistory: (value: unknown) => void = vi.fn()
    let finishBlame: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockReturnValue(new Promise(resolve => { finishHistory = resolve }))
    commands.getFileBlame.mockReturnValue(new Promise(resolve => { finishBlame = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.subject).toBe('Loading file history')
    expect(wrapper.text()).not.toContain('Loading file history')
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    await flushPromises()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.subject).toBe('Loading blame')
    expect(tasks.tasks[0]?.job).toEqual(commands.getFileBlame.mock.calls[0]?.[3])
    finishHistory({ status: 'ok', data: [] })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.subject).toBe('Loading blame')
    finishBlame({ status: 'ok', data: { revision: 'revision', path: 'new.txt', lines: [] } })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('tracks a selected-entry diff until its read finishes', async () => {
    let finishDiff: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockResolvedValue({ status: 'ok', data: [{
      sha: '1234567890', path: 'new.txt', previousPath: null,
      parentSha: null, summary: 'created', timestamp: 100,
    }] })
    commands.getDiffFile.mockReturnValue(new Promise(resolve => { finishDiff = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected, global: { stubs: { GcCommitDiffPreview: true } } })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === 'created')?.trigger('click')
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.subject).toBe('Loading file diff')
    finishDiff({ status: 'ok', data: { hunks: [] } })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('abandons a superseded diff without reporting success', async () => {
    let finishDiff: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockResolvedValue({ status: 'ok', data: [{
      sha: '1234567890', path: 'new.txt', previousPath: null,
      parentSha: null, summary: 'created', timestamp: 100,
    }] })
    commands.getDiffFile.mockReturnValue(new Promise(resolve => { finishDiff = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const settle = vi.spyOn(tasks, 'settle')
    const abandon = vi.spyOn(tasks, 'abandon')
    await wrapper.findAll('button').find(button => button.text() === 'created')?.trigger('click')
    const activeTask = tasks.tasks[0]?.id
    finishDiff({ status: 'superseded' })
    await flushPromises()
    expect(abandon).toHaveBeenCalledWith(activeTask)
    expect(settle).not.toHaveBeenCalled()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('preserves a prior failure when a newer diff is superseded', async () => {
    commands.getFileHistory.mockResolvedValueOnce({ status: 'error', error: { message: 'history failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: [{
        sha: '1234567890', path: 'new.txt', previousPath: null,
        parentSha: null, summary: 'created', timestamp: 100,
      }] })
    commands.getDiffFile.mockResolvedValue({ status: 'superseded' })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    expect(tasks.failures).toHaveLength(1)
    const priorFailure = tasks.failures[0]
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === 'created')?.trigger('click')
    await flushPromises()
    expect(tasks.failures).toEqual([priorFailure])
    expect(tasks.tasks).toHaveLength(0)
  })

  it('gives consecutive identical reads separate tasks', async () => {
    let finishFirst: (value: unknown) => void = vi.fn()
    let finishSecond: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockReturnValueOnce(new Promise(resolve => { finishFirst = resolve }))
      .mockReturnValueOnce(new Promise(resolve => { finishSecond = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected })
    const historyButton = wrapper.findAll('button').find(button => button.text() === 'File history')
    await historyButton?.trigger('click')
    const tasks = useBackgroundTasksStore()
    const first = tasks.tasks[0]
    const settle = vi.spyOn(tasks, 'settle')
    const abandon = vi.spyOn(tasks, 'abandon')
    await historyButton?.trigger('click')
    const second = tasks.tasks[0]
    expect(first?.id).not.toBe(second?.id)
    expect(first?.identityKey).not.toBe(second?.identityKey)
    expect(abandon).toHaveBeenCalledWith(first?.id)
    expect(tasks.tasks).toHaveLength(1)
    finishFirst({ status: 'ok', data: [] })
    await flushPromises()
    expect(tasks.tasks[0]?.id).toBe(second?.id)
    expect(settle).not.toHaveBeenCalled()
    finishSecond({ status: 'ok', data: [] })
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(second?.id)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(tasks.tasks).toHaveLength(0)
  })
})
