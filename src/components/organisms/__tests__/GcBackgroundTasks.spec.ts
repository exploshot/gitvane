import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

import GcBackgroundTasks from '@/components/organisms/GcBackgroundTasks.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { BACKGROUND_TASK_ANNOUNCE_MS, BACKGROUND_TASK_COPY, BACKGROUND_TASK_REVEAL_MS } from '@/constants/backgroundTasks'
import { INDEX_ACTIVITY_OPERATION } from '@/constants/indexedHistory'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const TRIGGER = '[data-ui="background-tasks.trigger"]'
const PANEL = '[data-ui="background-tasks.panel"]'
const ANNOUNCEMENT = '[data-ui="background-tasks.announcement"]'
const TIMER_BOUNDARY_MS = 1

vi.mock('@tauri-apps/api/core', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: vi.fn(() => false),
}))
vi.mock('@tauri-apps/api/event', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/event')>(), listen: vi.fn(),
}))

enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers() })
afterEach(() => { vi.useRealTimers() })

function setup() {
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  const subscribeHistoryProgress = vi.spyOn(tasks, 'subscribeHistoryProgress')
  const messages = useMessagesStore(pinia)
  const wrapper = mount(GcBackgroundTasks, { global: { plugins: [pinia] }, attachTo: document.body })
  return { tasks, messages, wrapper, subscribeHistoryProgress }
}

function panel(): HTMLElement | null {
  return document.body.querySelector<HTMLElement>(PANEL)
}

describe('GcBackgroundTasks', () => {
  it('shows pending keychain approval as a waiting background job', async () => {
    const { tasks, messages, wrapper } = setup()
    const id = tasks.begin({ kind: 'credential-approval', phase: 'queued', identityKey: 'account-1' })
    tasks.reveal(id)
    await nextTick()
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.queued-task"]')).toHaveLength(1)
    expect(panel()?.textContent).toContain(BACKGROUND_TASK_COPY.label('credential-approval', null))
    expect(messages.items).toHaveLength(0)
  })

  it('animates review analysis before measurable progress arrives', async () => {
    const { tasks, wrapper } = setup()
    const id = tasks.begin({ kind: 'review-analysis', phase: 'running' })
    tasks.report(id, 0, null)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await nextTick()
    expect(wrapper.find('[data-ui="background-tasks.status-indeterminate"]').exists()).toBe(true)
    await wrapper.get(TRIGGER).trigger('click')
    const bar = panel()?.querySelector('[data-ui="background-tasks.indeterminate"]')
    expect(bar?.getAttribute('role')).toBe('progressbar')
    expect(bar?.hasAttribute('aria-valuenow')).toBe(false)
    expect(panel()?.querySelector('[data-ui="background-tasks.progress"]')).toBeNull()
  })
  it('tracks history indexing from backend events after the Insights page closes', async () => {
    vi.mocked(isTauri).mockReturnValue(true)
    let publish: ((event: { payload: unknown }) => void) | undefined
    const stop = vi.fn()
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
      publish = handler as (event: { payload: unknown }) => void
      return stop
    })
    const { tasks, messages, wrapper } = setup()
    await flushPromises()
    const progress = { repoPath: '/repo', snapshot: 'one', totalCount: 100,
      activityIndexedCount: 100, lineIndexedCount: 20, activityComplete: false,
      activityCancelled: false, activityFailure: null, activityFailureCode: null }
    publish?.({ payload: progress })
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 120, total: 200 })
    publish?.({ payload: { ...progress, snapshot: 'two', activityIndexedCount: 0,
      lineIndexedCount: 0 } })
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.identityKey).toBe(INDEX_ACTIVITY_OPERATION)
    publish?.({ payload: { ...progress, snapshot: 'two', activityFailure: 'diff failed' } })
    expect(tasks.tasks).toHaveLength(0)
    expect(messages.items[0]?.text).toBe('diff failed')
    wrapper.unmount()
    expect(stop).toHaveBeenCalledOnce()
    publish?.({ payload: { ...progress, activityFailure: 'late failure' } })
    expect(messages.items).toHaveLength(1)
    vi.mocked(isTauri).mockReturnValue(false)
  })

  it('records a terminal indexing failure through the background task store', async () => {
    vi.mocked(isTauri).mockReturnValue(true)
    let publish: ((event: { payload: unknown }) => void) | undefined
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
      publish = handler as (event: { payload: unknown }) => void
      return vi.fn()
    })
    const { tasks, messages, wrapper, subscribeHistoryProgress } = setup()
    await flushPromises()
    expect(subscribeHistoryProgress).toHaveBeenCalledOnce()
    publish?.({ payload: { repoPath: '/repo', snapshot: 'one', totalCount: 1,
      activityIndexedCount: 0, lineIndexedCount: 0, activityComplete: false,
      activityCancelled: false, activityFailure: 'Index failed', activityFailureCode: null } })
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toEqual([expect.objectContaining({ kind: 'indexing', repoPath: '/repo', message: 'Index failed' })])
    expect(messages.items).toEqual([expect.objectContaining({ text: 'Index failed', count: 1 })])
    wrapper.unmount()
    vi.mocked(isTauri).mockReturnValue(false)
  })

  // see NGG-1964
  it('resolves backend activity without clearing a failed graph startup', async () => {
    vi.mocked(isTauri).mockReturnValue(true)
    let publish: ((event: { payload: unknown }) => void) | undefined
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
      publish = handler as (event: { payload: unknown }) => void
      return vi.fn()
    })
    const { tasks, messages, wrapper } = setup()
    await flushPromises()
    const retry = vi.fn()
    const firstId = tasks.recordFailure({ kind: 'indexing', repoPath: '/repo' },
      'Graph failed', retryAlways(retry))
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const progress = { repoPath: '/repo', snapshot: 'backend-snapshot', totalCount: 1,
      activityIndexedCount: 0, lineIndexedCount: 0, activityComplete: false,
      activityCancelled: false, activityFailure: null, activityFailureCode: null }
    publish?.({ payload: progress })
    expect(tasks.tasks).toHaveLength(1)
    publish?.({ payload: { ...progress, activityFailure: 'Backend failed' } })

    expect(tasks.failures).toHaveLength(2)
    expect(messages.items).toHaveLength(2)
    expect(tasks.failures.find(failure => failure.id === firstId)).toMatchObject({ identityKey: null, message: 'Graph failed' })
    expect(messages.items.find(item => item.id === messageId)).toMatchObject({ text: 'Graph failed', count: 1 })
    const activityFailure = tasks.failures.find(failure => failure.identityKey === INDEX_ACTIVITY_OPERATION)
    expect(activityFailure).toMatchObject({ message: 'Backend failed', retry: null })
    publish?.({ payload: { ...progress, activityComplete: true } })
    expect(tasks.failures).toMatchObject([{ id: firstId, message: 'Graph failed' }])
    expect(messages.items).toMatchObject([{ id: messageId, text: 'Graph failed' }])
    tasks.retry(firstId)
    expect(retry).toHaveBeenCalledOnce()
    tasks.resolveFailure({ kind: 'indexing', repoPath: '/repo', subject: null, identityKey: null })
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
    wrapper.unmount()
    vi.mocked(isTauri).mockReturnValue(false)
  })

  it('ignores a listener rejection after unmount', async () => {
    vi.mocked(isTauri).mockReturnValue(true)
    let rejectListen: (reason: unknown) => void = () => {}
    vi.mocked(listen).mockImplementation(() => new Promise<() => void>((_resolve, reject) => { rejectListen = reject }))
    const callsBefore = vi.mocked(listen).mock.calls.length
    const { tasks, messages, wrapper } = setup()
    expect(vi.mocked(listen).mock.calls.length).toBe(callsBefore + 1)
    wrapper.unmount()
    rejectListen(new Error('Late listener failure'))
    await flushPromises()
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
    vi.mocked(isTauri).mockReturnValue(false)
  })

  it('records a listener rejection while mounted exactly once', async () => {
    vi.mocked(isTauri).mockReturnValue(true)
    vi.mocked(listen).mockRejectedValueOnce(new Error('Listener failure'))
    const { tasks, messages, wrapper } = setup()
    await flushPromises()
    expect(tasks.failures).toEqual([expect.objectContaining({ kind: 'indexing', message: 'Error: Listener failure' })])
    expect(messages.items).toEqual([expect.objectContaining({ text: 'Error: Listener failure', count: 1 })])
    wrapper.unmount()
    vi.mocked(isTauri).mockReturnValue(false)
  })

  it('shows repository pull request sync in the background jobs view', async () => {
    const { tasks, wrapper } = setup()
    tasks.begin({ phase: 'running', kind: 'pr-sync', repoPath: '/repo', subject: 'group/project' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('pr-sync', 'group/project'))
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()?.textContent).toContain(BACKGROUND_TASK_COPY.label('pr-sync', 'group/project'))
  })

  it('shows queued jobs separately and deduplicates identical diff rows', async () => {
    const { tasks, wrapper } = setup()
    const first = tasks.begin({ kind: 'diff', repoPath: '/repo', detail: 'dirty.txt', phase: 'queued' })
    const second = tasks.begin({ kind: 'diff', repoPath: '/repo', detail: 'dirty.txt', phase: 'queued' })
    expect(second).not.toBe(first)
    expect(tasks.tasks[0]?.id).toBe(first)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.queued-task"]')).toHaveLength(1)
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.task"]')).toHaveLength(0)
    tasks.setPhase(first, 'running')
    await nextTick()
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.queued-task"]')).toHaveLength(0)
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.task"]')).toHaveLength(1)
    expect(panel()?.querySelector('[data-ui="background-tasks.queued-wait"]')?.textContent)
      .toBe(BACKGROUND_TASK_COPY.waited(BACKGROUND_TASK_REVEAL_MS))
  })

  it('cancels a queued job from its row', async () => {
    const { tasks, wrapper } = setup()
    const cancel = vi.fn()
    tasks.begin({ kind: 'diff', repoPath: '/repo', detail: 'dirty.txt', phase: 'queued', cancel })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    const row = panel()?.querySelector('[data-ui="background-tasks.queued-task"]')
    const button = row?.querySelector<HTMLButtonElement>('[data-ui="background-tasks.cancel"]')
    expect(button).toBeDefined()
    button?.click()
    await nextTick()
    expect(cancel).toHaveBeenCalledOnce()
    expect(button?.disabled).toBe(true)
    expect(button?.textContent).toBe(BACKGROUND_TASK_COPY.cancelling)
  })

  it('shows a workspace restore in Background jobs until it settles', async () => {
    const { tasks, wrapper } = setup()
    const task = tasks.begin({ phase: 'running', kind: 'workspace-restore', repoPath: '/repo' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('workspace-restore', null))
    await wrapper.get(TRIGGER).trigger('click')
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.task"]')).toHaveLength(1)
    tasks.settle(task)
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.task"]')).toBeNull()
    expect(panel()?.querySelector('[data-ui="background-tasks.idle"]')?.textContent).toBe(BACKGROUND_TASK_COPY.idle)
  })

  it('renders clone stage progress in the shared Background jobs row', async () => {
    const { tasks, wrapper } = setup()
    const id = tasks.begin({ phase: 'running', kind: 'clone', subject: '/repo' })
    tasks.describe(id, 'Receiving objects…')
    tasks.report(id, 3, 9)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.task-label"]')?.textContent)
      .toBe(BACKGROUND_TASK_COPY.label('clone', '/repo'))
    expect(panel()?.querySelector('[data-ui="background-tasks.detail"]')?.textContent).toBe('Receiving objects…')
    expect(panel()?.querySelector('[data-ui="background-tasks.count"]')?.textContent)
      .toBe(BACKGROUND_TASK_COPY.count(3, 9))
  })

  it('shows clone terminal outcomes in Background jobs', async () => {
    const { tasks, messages, wrapper } = setup()
    const finished = tasks.begin({ phase: 'running', kind: 'clone', subject: '/finished' })
    const cancelled = tasks.begin({ phase: 'running', kind: 'clone', subject: '/cancelled' })
    const failed = tasks.begin({ phase: 'running', kind: 'clone', subject: '/failed' })
    tasks.finishClone(finished, 'finished')
    tasks.finishClone(cancelled, 'cancelled')
    tasks.finishClone(failed, 'failed', 'Clone failed')
    await nextTick()
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.completed-task"]')).toHaveLength(3)
    expect(panel()?.textContent).toContain(BACKGROUND_TASK_COPY.finished)
    expect(panel()?.textContent).toContain(BACKGROUND_TASK_COPY.cancelled)
    expect(panel()?.textContent).toContain(BACKGROUND_TASK_COPY.failed)
    const rows = [...(panel()?.querySelectorAll('[data-ui="background-tasks.completed-task"]') ?? [])]
    expect(rows.map(row => row.querySelector('[data-ui="background-tasks.outcome"]')?.textContent))
      .toEqual([BACKGROUND_TASK_COPY.finished, BACKGROUND_TASK_COPY.cancelled, BACKGROUND_TASK_COPY.failed])
    expect(wrapper.findAllComponents(GcIcon)
      .filter(icon => icon.element.closest('[data-ui="background-tasks.completed-task"]') !== null)
      .map(icon => icon.props('name'))).toEqual(['check', 'close', 'failed'])
    expect(rows[2]?.textContent).not.toContain('Clone failed')
    expect(messages.items[0]?.text).toBe('Clone failed')
  })

  it('summarizes the most recently completed clone outcome', async () => {
    const { tasks, wrapper } = setup()
    const first = tasks.begin({ phase: 'running', kind: 'clone', subject: '/first' })
    const second = tasks.begin({ phase: 'running', kind: 'clone', subject: '/second' })
    vi.setSystemTime(new Date('2026-10-13T10:00:00.000Z'))
    tasks.finishClone(second, 'cancelled')
    vi.setSystemTime(new Date('2026-10-13T10:00:01.000Z'))
    tasks.finishClone(first, 'finished')
    await nextTick()
    expect(wrapper.get(TRIGGER).attributes('aria-label'))
      .toBe(`${BACKGROUND_TASK_COPY.trigger}: ${BACKGROUND_TASK_COPY.label('clone', '/first')} ${BACKGROUND_TASK_COPY.finished.toLocaleLowerCase()}`)
    expect(tasks.tasks.find(task => task.id === first)?.completedAt).toBe(Date.parse('2026-10-13T10:00:01.000Z'))
  })

  it('labels agent run loading in Background tasks', async () => {
    const { tasks, wrapper } = setup()
    tasks.begin({ phase: 'running', kind: 'agentRuns', repoPath: '/work/repository' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('agentRuns', null))
  })

  it('renders nothing visible while idle but keeps a polite live region mounted', () => {
    const { wrapper } = setup()
    expect(wrapper.find(TRIGGER).exists()).toBe(false)
    const region = wrapper.get(ANNOUNCEMENT)
    expect(region.attributes('aria-live')).toBe('polite')
    expect(region.text()).toBe('')
  })

  it('shows the current task label with a spinner and +N for the other running tasks', async () => {
    const { tasks, wrapper } = setup()
    tasks.begin({ phase: 'running', kind: 'refresh', repoPath: '/repo' })
    await nextTick()
    expect(wrapper.find(TRIGGER).exists()).toBe(false)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('refresh', null))
    expect(wrapper.find('[data-ui="background-tasks.more"]').exists()).toBe(false)
    tasks.begin({ phase: 'running', kind: 'fetch', repoPath: '/repo', subject: 'origin' })
    tasks.begin({ phase: 'running', kind: 'indexing', repoPath: '/other' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.running).toHaveLength(3)
    expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('refresh', null))
    expect(wrapper.get('[data-ui="background-tasks.more"]').text()).toBe(BACKGROUND_TASK_COPY.more(2))
    expect(wrapper.get(TRIGGER).attributes('aria-expanded')).toBe('false')
  })

  it('opens a drop-up popover listing every running task and closes it on Escape with focus returned', async () => {
    const { tasks, wrapper } = setup()
    const cancel = vi.fn()
    tasks.begin({ phase: 'running', kind: 'pull', repoPath: '/work/repo', subject: 'main', cancel })
    const indexing = tasks.begin({ phase: 'running', kind: 'indexing', repoPath: '/work/other' })
    tasks.report(indexing, 40, 160)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    const trigger = wrapper.get(TRIGGER)
    await trigger.trigger('click')
    await nextTick()
    expect(trigger.attributes('aria-expanded')).toBe('true')
    const opened = panel()
    expect(opened).not.toBeNull()
    expect(opened?.getAttribute('role')).toBe('dialog')
    expect(trigger.attributes('aria-controls')).toBe(opened?.id)
    expect(document.activeElement).toBe(opened)
    const rows = [...(opened?.querySelectorAll('[data-ui="background-tasks.task"]') ?? [])]
    expect(rows).toHaveLength(2)
    expect(rows.map(row => row.querySelector('[data-ui="background-tasks.task-label"]')?.textContent))
      .toEqual([BACKGROUND_TASK_COPY.label('pull', 'main'), BACKGROUND_TASK_COPY.label('indexing', null)])
    expect(rows.map(row => row.querySelector('[data-ui="background-tasks.repository"]')?.textContent)).toEqual(['repo', 'other'])
    const progress = opened?.querySelectorAll('[data-ui="background-tasks.progress"]') ?? []
    expect(progress).toHaveLength(1)
    expect(progress[0]?.getAttribute('aria-valuenow')).toBe('25')
    expect(rows[0]?.querySelector('[data-ui="background-tasks.elapsed"]')?.textContent).toBe(BACKGROUND_TASK_COPY.elapsed(BACKGROUND_TASK_REVEAL_MS))
    const cancelButtons = opened?.querySelectorAll<HTMLButtonElement>('[data-ui="background-tasks.cancel"]') ?? []
    expect(cancelButtons).toHaveLength(1)
    cancelButtons[0]?.click()
    await nextTick()
    expect(cancel).toHaveBeenCalledOnce()
    expect(cancelButtons[0]?.disabled).toBe(true)
    expect(cancelButtons[0]?.textContent).toBe(BACKGROUND_TASK_COPY.cancelling)

    opened?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    await nextTick()
    expect(panel()).toBeNull()
    expect(trigger.attributes('aria-expanded')).toBe('false')
    expect(document.activeElement).toBe(trigger.element)
  })

  it('toggles the popover from the trigger and closes it on an outside pointer press', async () => {
    const { tasks, wrapper } = setup()
    tasks.begin({ phase: 'running', kind: 'refresh', repoPath: '/repo' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()).not.toBeNull()
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()).toBeNull()
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()).not.toBeNull()
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(panel()).toBeNull()
  })

  it('keeps the popover open with an idle note when the last task settles', async () => {
    const { tasks, wrapper } = setup()
    const id = tasks.begin({ phase: 'running', kind: 'refresh', repoPath: '/repo' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    tasks.settle(id)
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.idle"]')?.textContent).toBe(BACKGROUND_TASK_COPY.idle)
    expect(wrapper.find(TRIGGER).exists()).toBe(true)
  })

  it('tracks PR file paging by PR identity with determinate progress and settles on completion', async () => {
    const { tasks, wrapper } = setup()
    const id = tasks.begin({ phase: 'running', kind: 'pr-files', subject: 'group/project#14' })
    tasks.report(id, 1200, 3145)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()

    expect(panel()?.querySelector('[data-ui="background-tasks.task-label"]')?.textContent).toBe(BACKGROUND_TASK_COPY.label('pr-files', 'group/project#14'))
    expect(panel()?.querySelector('[data-ui="background-tasks.repository"]')?.textContent).toBe('group/project#14')
    expect(wrapper.get('[data-ui="background-tasks.status-progress"] span').attributes('style')).toContain('width: 38%')
    expect(panel()?.querySelector('[data-ui="background-tasks.progress"]')?.getAttribute('aria-valuenow')).toBe('38')
    expect(panel()?.querySelector('[data-ui="background-tasks.count"]')?.textContent).toBe('1,200 / 3,145')

    tasks.settle(id)
    await nextTick()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('opens review stack page progress and its phase detail from the footer', async () => {
    const { tasks, wrapper } = setup()
    const id = tasks.begin({ phase: 'running', kind: 'review-analysis-page', subject: 'group/project#14', detail: 'Stack 2 of 4 · Resolving repository' })
    tasks.report(id, 0, 1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await wrapper.get(TRIGGER).trigger('click')
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.task-label"]')?.textContent)
      .toBe(BACKGROUND_TASK_COPY.label('review-analysis-page', 'group/project#14'))
    expect(panel()?.querySelector('[data-ui="background-tasks.detail"]')?.textContent).toContain('Stack 2 of 4')
    expect(panel()?.querySelector('[data-ui="background-tasks.progress"]')?.getAttribute('aria-valuenow')).toBe('0')
    tasks.describe(id, 'Stack 2 of 4 · Preparing repository')
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.detail"]')?.textContent).toContain('Preparing repository')
    tasks.report(id, 1, 1)
    await nextTick()
    expect(panel()?.querySelector('[data-ui="background-tasks.progress"]')?.getAttribute('aria-valuenow')).toBe('100')
    tasks.settle(id)
    await nextTick()
    expect(panel()?.querySelectorAll('[data-ui="background-tasks.task"]')).toHaveLength(0)
  })

  it('records a task failure and its retry in the message centre', async () => {
    const { tasks, messages, wrapper } = setup()
    const retry = vi.fn()
    tasks.fail(tasks.begin({ phase: 'running', kind: 'pr-load', subject: 'group/project#14', detail: 'Timed out reading the review' }),
      'Provider unavailable', retryAlways(retry))
    await nextTick()
    expect(tasks.tasks).toHaveLength(0)
    expect(wrapper.find(TRIGGER).exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Provider unavailable')
    expect(messages.items).toHaveLength(1)
    expect(messages.items).toMatchObject([{ text: 'Provider unavailable', identity: { kind: 'pr-load' } }])
    expect(tasks.failures).toMatchObject([{ detail: 'Timed out reading the review' }])
    await messages.act(messages.items[0]!.id)
    expect(retry).toHaveBeenCalledOnce()
  })

  it('announces status changes through the live region at most once per throttle window', async () => {
    const { tasks, wrapper } = setup()
    const refresh = tasks.begin({ phase: 'running', kind: 'refresh', repoPath: '/repo' })
    await nextTick()
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    await nextTick()
    await vi.runOnlyPendingTimersAsync()
    await nextTick()
    expect(wrapper.get(ANNOUNCEMENT).text()).toBe(BACKGROUND_TASK_COPY.label('refresh', null))
    tasks.begin({ phase: 'running', kind: 'fetch', repoPath: '/repo', subject: 'origin' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    tasks.settle(refresh)
    await nextTick()
    expect(wrapper.get(ANNOUNCEMENT).text()).toBe(BACKGROUND_TASK_COPY.label('refresh', null))
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_ANNOUNCE_MS - BACKGROUND_TASK_REVEAL_MS - TIMER_BOUNDARY_MS)
    expect(wrapper.get(ANNOUNCEMENT).text()).toBe(BACKGROUND_TASK_COPY.label('refresh', null))
    await vi.advanceTimersByTimeAsync(TIMER_BOUNDARY_MS)
    expect(wrapper.get(ANNOUNCEMENT).text()).toBe(BACKGROUND_TASK_COPY.label('fetch', 'origin'))
  })

  it('disables a message action when its retry is unavailable', async () => {
    const { tasks, messages, wrapper } = setup()
    const run = vi.fn()
    tasks.recordFailure({ kind: 'fetch', repoPath: '/elsewhere', subject: 'origin' }, 'offline', { available: () => false, run })
    await nextTick()
    expect(wrapper.find(TRIGGER).exists()).toBe(false)
    expect(messages.items[0]?.action?.disabled?.()).toBe(true)
    await messages.act(messages.items[0]!.id)
    expect(run).not.toHaveBeenCalled()
  })
})
