import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, shallowRef, watch } from 'vue'
import { createPinia, setActivePinia } from 'pinia'

import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { isDiffContext, useDiffContext } from '@/composables/useDiffContext'
import { DIFF_CONTEXT, DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { DiffContext, DiffFile, DiffLine, IpcError, Result } from '@/types/generated/bindings'

const { getDiffContext, issueJobSequence, cancelJob } = vi.hoisted(() => ({
  getDiffContext: vi.fn(), issueJobSequence: vi.fn(), cancelJob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffContext, issueJobSequence, cancelJob } }))
enableAutoUnmount(afterEach)
afterEach(() => vi.useRealTimers())
beforeEach(() => {
  setActivePinia(createPinia())
  getDiffContext.mockReset()
  cancelJob.mockReset()
  cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  let sequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
})

const context: DiffContext = {
  id: 'snapshot-a', target: { kind: 'workdirToIndex' }, oldPathBytes: [102], newPathBytes: [102],
  oldLineCount: 120, newLineCount: 120,
}

function fixture(): DiffFile {
  return {
    oldPath: 'file.txt', newPath: 'file.txt', status: 'modified', binary: false,
    context, contextUnavailableReason: null,
    hunks: [
      { ...mixedHunk, header: '@@ -31,3 +31,4 @@', oldStart: 31, oldLines: 3, newStart: 31, newLines: 4 },
      { ...mixedHunk, header: '@@ -84,2 +85,1 @@', oldStart: 84, oldLines: 2, newStart: 85, newLines: 1 },
    ],
  }
}

function lines(oldStart: number, newStart: number, count: number): DiffLine[] {
  return Array.from({ length: count }, (_, index) => {
    const content = `source ${oldStart + index}\n`
    return { origin: 'context', oldLineno: oldStart + index, newLineno: newStart + index,
      content, rawContent: [...new TextEncoder().encode(content)] }
  })
}

function respond() {
  getDiffContext.mockImplementation(async (_path: string, request: { oldStart: number; newStart: number; count: number }) =>
    ({ status: 'ok', data: lines(request.oldStart, request.newStart, request.count) }))
}

function setup(initial = fixture()) {
  const file = shallowRef<DiffFile>(initial)
  const repoPath = shallowRef<string | null>('/repo')
  let state!: ReturnType<typeof useDiffContext>
  const wrapper = mount(defineComponent({ setup() { state = useDiffContext(file, repoPath, {}); return () => null } }))
  return { file, repoPath, state, wrapper }
}

function observeGapTasks(state: ReturnType<typeof useDiffContext>) {
  return useBackgroundTasksStore().observeGaps(() => state.gaps.value.map(gap => ({
    key: String(gap.id), loading: gap.loading, error: gap.error, code: gap.errorCode,
    job: gap.job ?? null, submitted: gap.submitted === true, replay: () => { void state.expand(gap.id, gap.direction ?? 'down') },
  })))
}

function deferred() {
  let resolve!: (value: Result<DiffLine[], IpcError>) => void
  const promise = new Promise<Result<DiffLine[], IpcError>>(done => { resolve = done })
  return { resolve, promise }
}

it('expands the same context in two diff panes without superseding either pane', async () => {
  const requests = [deferred(), deferred()]
  getDiffContext.mockImplementationOnce(() => requests[0]!.promise)
    .mockImplementationOnce(() => requests[1]!.promise)
  const first = setup()
  const second = setup()
  const firstExpansion = first.state.expand(1, 'up')
  const secondExpansion = second.state.expand(1, 'up')
  await vi.waitFor(() => expect(getDiffContext).toHaveBeenCalledTimes(2))
  expect(cancelJob).not.toHaveBeenCalled()
  for (const [index, request] of getDiffContext.mock.calls.entries()) {
    const input = request[1] as { oldStart: number; newStart: number; count: number }
    requests[index]!.resolve({ status: 'ok', data: lines(input.oldStart, input.newStart, input.count) })
  }
  await Promise.all([firstExpansion, secondExpansion])
  expect(first.state.gaps.value[1]!.tail).toHaveLength(DIFF_CONTEXT.linesPerRequest)
  expect(second.state.gaps.value[1]!.tail).toHaveLength(DIFF_CONTEXT.linesPerRequest)
})

it('keeps recovered scheduler saturation out of the diff context error row', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  getDiffContext.mockResolvedValueOnce({ status: 'error', error: {
    code: 'scheduler_saturated', message: 'queue is full',
  } }).mockImplementationOnce(async (_path: string, request: { oldStart: number; newStart: number; count: number }) =>
    ({ status: 'ok', data: lines(request.oldStart, request.newStart, request.count) }))
  const { state } = setup()
  const stop = observeGapTasks(state)
  const loading = state.expand(1, 'up')
  await flushPromises()
  const firstJob = state.gaps.value[1]?.job
  expect(firstJob).toMatchObject({ sequence: expect.any(Number) })
  expect(state.gaps.value[1]).toMatchObject({ loading: true, error: null, errorCode: null, submitted: false })
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued', job: firstJob }])
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
  await loading
  expect(getDiffContext).toHaveBeenCalledTimes(2)
  expect(getDiffContext.mock.calls[0]?.[2].sequence).not.toBe(getDiffContext.mock.calls[1]?.[2].sequence)
  expect(state.gaps.value[1]).toMatchObject({ loading: false, error: null, errorCode: null })
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  stop()
})

it.each(['result', 'rejection', 'wrapped-rejection'] as const)('keeps a %s busy diff context queued beyond the retry budget', async kind => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const error = { code: 'scheduler_saturated', message: 'queue is full' }
  const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
  for (let attempt = 0; attempt < busyResponses; attempt += 1) {
    if (kind === 'result') getDiffContext.mockResolvedValueOnce({ status: 'error', error })
    else getDiffContext.mockRejectedValueOnce(kind === 'rejection' ? error : { ipcError: error })
  }
  getDiffContext.mockImplementationOnce(async (_path: string, request: { oldStart: number; newStart: number; count: number }) =>
    ({ status: 'ok', data: lines(request.oldStart, request.newStart, request.count) }))
  const { state } = setup()
  const stop = observeGapTasks(state)
  const loading = state.expand(1, 'up')
  await flushPromises()
  expect(getDiffContext).toHaveBeenCalledTimes(1)
  expect(state.gaps.value[1]).toMatchObject({ loading: true, errorCode: null })
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
  expect(useMessagesStore().items).toHaveLength(0)
  for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
    expect(getDiffContext).toHaveBeenCalledTimes(attempt + 1)
    if (attempt < busyResponses) {
      expect(state.gaps.value[1]?.loading).toBe(true)
      expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
      expect(useMessagesStore().items).toHaveLength(0)
    }
  }
  await loading
  const jobs = getDiffContext.mock.calls.map(([, , job]) => job.sequence)
  expect(jobs).toHaveLength(busyResponses + 1)
  expect(new Set(jobs).size).toBe(jobs.length)
  expect(state.gaps.value[1]).toMatchObject({ loading: false, error: null, errorCode: null })
  expect(state.gaps.value[1]?.tail).toHaveLength(DIFF_CONTEXT.linesPerRequest)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  stop()
})

describe('omitted diff context', () => {
  it('accepts root context with no old lines and exposes no unchanged expansion', async () => {
    const rootContext: DiffContext = { ...context, target: { kind: 'emptyTreeToTree', newSha: 'a'.repeat(40) },
      oldPathBytes: null, oldLineCount: 0, newLineCount: 3 }
    const file: DiffFile = { ...fixture(), status: 'added', oldPath: null, context: rootContext,
      hunks: [{ ...mixedHunk, selection: null, oldStart: 0, oldLines: 0, newStart: 1, newLines: 3 }] }
    expect(isDiffContext(rootContext)).toBe(true)
    const { state } = setup(file)
    expect(state.gaps.value).toHaveLength(2)
    expect(state.gaps.value.map(gap => gap.count)).toEqual([0, 0])
    expect(state.unavailableReason.value).toBeNull()
    await state.expand(0, 'up')
    expect(getDiffContext).not.toHaveBeenCalled()
  })

  it('derives before, between and after gaps with unequal hunk line counts', () => {
    const { state } = setup()
    expect(state.gaps.value).toHaveLength(3)
    expect(state.gaps.value.map(({ id, oldStart, newStart, count, allowUp, allowDown }) =>
      ({ id, oldStart, newStart, count, allowUp, allowDown }))).toEqual([
      { id: 0, oldStart: 1, newStart: 1, count: 30, allowUp: true, allowDown: false },
      { id: 1, oldStart: 34, newStart: 35, count: 50, allowUp: true, allowDown: true },
      { id: 2, oldStart: 86, newStart: 86, count: 35, allowUp: false, allowDown: true },
    ])
  })

  it('fetches from both ends in source order without duplicates when the requests meet', async () => {
    respond()
    const original = fixture()
    const originalJson = JSON.stringify(original)
    const { state, file } = setup(original)
    await state.expand(1, 'up')
    await state.expand(1, 'down')
    await state.expand(1, 'up')
    await state.expand(1, 'down')
    expect(getDiffContext.mock.calls.map(([, request]) => [request.oldStart, request.newStart, request.count])).toEqual([
      [64, 65, 20], [34, 35, 20], [54, 55, 10],
    ])
    const gap = state.gaps.value[1]!
    expect(gap.count).toBe(0)
    const displayed = [...gap.head, ...gap.tail]
    expect(displayed).toHaveLength(50)
    expect(displayed.map(line => line.oldLineno)).toEqual(Array.from({ length: 50 }, (_, index) => index + 34))
    expect(new Set(displayed.map(line => line.oldLineno)).size).toBe(displayed.length)
    expect(state.hasExpanded.value).toBe(true)
    expect(file.value).toBe(original)
    expect(file.value.hunks[0]!.selection).toBe(mixedHunk.selection)
    expect(JSON.stringify(original)).toBe(originalJson)
  })

  it('restricts beginning and ending controls and restores the full omitted range with Show less', async () => {
    respond()
    const { state } = setup()
    await state.expand(0, 'down')
    await state.expand(2, 'up')
    expect(getDiffContext).not.toHaveBeenCalled()
    await state.expand(0, 'up')
    await state.expand(2, 'down')
    expect(getDiffContext.mock.calls.map(([, request]) => [request.oldStart, request.count])).toEqual([[11, 20], [86, 20]])
    expect(state.gaps.value[0]!.tail).toHaveLength(20)
    expect(state.gaps.value[2]!.head).toHaveLength(20)
    state.showLessAll()
    expect(state.gaps.value).toHaveLength(3)
    expect(state.gaps.value.map(gap => gap.count)).toEqual([30, 50, 35])
    expect(state.gaps.value.every(gap => gap.head.length === 0 && gap.tail.length === 0)).toBe(true)
    expect(state.hasExpanded.value).toBe(false)
  })

  it.each(['addition', 'deletion'] as const)('handles a zero-line %s side at file start', mode => {
    const added = mode === 'addition'
    const hunk = { ...mixedHunk, oldStart: added ? 0 : 1, oldLines: added ? 0 : 2,
      newStart: added ? 1 : 0, newLines: added ? 2 : 0 }
    const { state } = setup({ ...fixture(), context: { ...context, oldLineCount: added ? 3 : 5,
      newLineCount: added ? 5 : 3 }, hunks: [hunk] })
    expect(state.gaps.value).toHaveLength(2)
    expect(state.gaps.value[0]!.count).toBe(0)
    expect(state.gaps.value[1]).toMatchObject({ oldStart: added ? 1 : 3, newStart: added ? 3 : 1, count: 3 })
    expect(state.unavailableReason.value).toBeNull()
  })

  it('marks a context job submitted only after the context IPC promise resolves', async () => {
    const pending = deferred()
    getDiffContext.mockReturnValueOnce(pending.promise)
    const { state } = setup()
    const transitions: boolean[] = []
    const stop = watch(() => state.gaps.value[1]?.submitted === true, value => { transitions.push(value) }, { flush: 'sync' })
    const request = state.expand(1, 'down')
    await vi.waitFor(() => expect(getDiffContext).toHaveBeenCalledOnce())
    expect(state.gaps.value[1]?.loading).toBe(true)
    expect(state.gaps.value[1]?.direction).toBe('down')
    expect(state.gaps.value[1]?.submitted).toBe(false)
    expect(transitions).not.toContain(true)
    pending.resolve({ status: 'ok', data: lines(34, 35, 20) })
    await request
    expect(transitions).toContain(true)
    stop()
  })

  it('clears the submitted flag while a later expansion of the same gap is pending', async () => {
    getDiffContext.mockResolvedValueOnce({ status: 'ok', data: lines(34, 35, 20) })
    const { state } = setup()
    await state.expand(1, 'down')
    expect(state.gaps.value[1]?.submitted).toBe(true)
    const pending = deferred()
    getDiffContext.mockReturnValueOnce(pending.promise)
    const request = state.expand(1, 'down')
    await vi.waitFor(() => expect(getDiffContext).toHaveBeenCalledTimes(2))
    expect(state.gaps.value[1]).toMatchObject({ loading: true, submitted: false })
    pending.resolve({ status: 'ok', data: lines(54, 55, 20) })
    await request
    expect(state.gaps.value[1]?.submitted).toBe(true)
  })

  it('serializes requests per gap while permitting independent gaps to load', async () => {
    const pending = deferred()
    getDiffContext.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ status: 'ok', data: lines(11, 11, 20) })
    const { state } = setup()
    const first = state.expand(1, 'down')
    await vi.waitFor(() => expect(state.gaps.value[1]!.loading).toBe(true))
    await state.expand(1, 'up')
    await state.expand(0, 'up')
    expect(getDiffContext).toHaveBeenCalledTimes(2)
    pending.resolve({ status: 'ok', data: lines(34, 35, 20) })
    await first
    expect(state.gaps.value[1]).toMatchObject({ count: 30, loading: false })
  })

  it('preserves loaded and pending context across a same-snapshot refresh with new hunk selections', async () => {
    respond()
    const { state, file } = setup()
    await state.expand(1, 'down')
    const loaded = state.gaps.value[1]!.head
    expect(loaded).toHaveLength(20)
    const pending = deferred()
    getDiffContext.mockReturnValueOnce(pending.promise)
    const request = state.expand(1, 'up')
    await vi.waitFor(() => expect(state.gaps.value[1]!.loading).toBe(true))
    file.value = { ...file.value, context: { ...context },
      hunks: file.value.hunks.map(hunk => ({ ...hunk, selection: { id: 'fresh-selection', lines: { kind: 'wholeHunk' as const } } })) }
    expect(state.gaps.value[1]!.head).toBe(loaded)
    expect(state.gaps.value[1]!.loading).toBe(true)
    pending.resolve({ status: 'ok', data: lines(64, 65, 20) })
    await request
    expect(state.gaps.value[1]).toMatchObject({ count: 10, loading: false })
    expect(state.gaps.value[1]!.tail).toHaveLength(20)
    expect(file.value.hunks).toHaveLength(2)
    expect(file.value.hunks.every(hunk => hunk.selection?.id === 'fresh-selection')).toBe(true)
  })

  it.each(['repository', 'file', 'snapshot', 'unmount'] as const)('rejects responses after %s changes', async change => {
    const pending = deferred()
    getDiffContext.mockReturnValue(pending.promise)
    const { state, file, repoPath, wrapper } = setup()
    const request = state.expand(1, 'down')
    if (change === 'repository') repoPath.value = '/other'
    else if (change === 'file') file.value = { ...file.value, newPath: 'other.txt' }
    else if (change === 'snapshot') file.value = { ...file.value, context: { ...context, id: 'snapshot-b' } }
    else wrapper.unmount()
    pending.resolve({ status: 'ok', data: lines(34, 35, 20) })
    await request
    expect(state.hasExpanded.value).toBe(false)
    if (change !== 'unmount') {
      expect(state.gaps.value).toHaveLength(3)
      expect(state.gaps.value[1]).toMatchObject({ count: 50, loading: false })
    }
  })

  it('removes cancelled requests immediately and ignores their late response', async () => {
    const pending = deferred()
    getDiffContext.mockReturnValueOnce(pending.promise)
    const { state } = setup()
    const cancelledRequest = state.expand(1, 'down')
    await vi.waitFor(() => expect(getDiffContext).toHaveBeenCalledTimes(1))
    state.showLess(1)
    expect(state.gaps.value[1]!.loading).toBe(false)
    respond()
    await state.expand(1, 'down')
    expect(getDiffContext).toHaveBeenCalledTimes(2)
    expect(state.gaps.value[1]!.head).toHaveLength(20)
    pending.resolve({ status: 'ok', data: lines(34, 35, 20) })
    await cancelledRequest
    expect(state.gaps.value[1]).toMatchObject({ count: 30, head: lines(34, 35, 20), tail: [], loading: false })
  })

  it('retains loaded context on failure and lets the same direction retry', async () => {
    respond()
    const { state } = setup()
    await state.expand(1, 'down')
    getDiffContext.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Snapshot changed' } })
    await state.expand(1, 'up')
    expect(state.gaps.value[1]).toMatchObject({ count: 30, loading: false, error: 'Snapshot changed' })
    expect(state.gaps.value[1]!.head).toHaveLength(20)
    await state.expand(1, 'up')
    expect(state.gaps.value[1]).toMatchObject({ count: 10, loading: false, error: null })
  })

  it.each(['empty', 'extra', 'numbering', 'origin', 'byte', 'display', 'oversized'] as const)('rejects a malformed %s response without adopting lines', async kind => {
    const response = lines(34, 35, 20)
    if (kind === 'empty') response.length = 0
    else if (kind === 'extra') response.push(...lines(54, 55, 1))
    else if (kind === 'numbering') response[1]!.oldLineno = 34
    else if (kind === 'origin') response[0]!.origin = 'addition'
    else if (kind === 'byte') response[0]!.rawContent = [256]
    else if (kind === 'display') response[0]!.content = '<script>forged()</script>'
    else response[0]!.rawContent = Array.from({ length: DIFF_CONTEXT.maximumResponseBytes + 1 }, () => 10)
    getDiffContext.mockResolvedValue({ status: 'ok', data: response })
    const { state } = setup()
    await state.expand(1, 'down')
    expect(getDiffContext).toHaveBeenCalledTimes(1)
    expect(state.gaps.value[1]).toMatchObject({ count: 50, head: [], tail: [], loading: false, error: DIFF_CONTEXT_COPY.invalid })
  })

  it('preserves exact invalid UTF-8 and BOM bytes with their source display text', async () => {
    const response = lines(34, 35, 20)
    response[0] = { ...response[0]!, rawContent: [255, 10], content: '�\n' }
    response[1] = { ...response[1]!, rawContent: [239, 187, 191, 10], content: '\uFEFF\n' }
    getDiffContext.mockResolvedValue({ status: 'ok', data: response })
    const { state } = setup()
    await state.expand(1, 'down')
    expect(state.gaps.value[1]!.head).toHaveLength(20)
    expect(state.gaps.value[1]!.head[0]).toBe(response[0])
    expect(state.gaps.value[1]!.head[1]).toBe(response[1])
  })

  it('rejects serialization overhead beyond the response cap even when raw bytes fit', async () => {
    const response = lines(34, 35, 20)
    const rawCount = DIFF_CONTEXT.maximumResponseBytes / 4
    response[0] = { ...response[0]!, rawContent: Array.from({ length: rawCount }, () => 255), content: '�'.repeat(rawCount) }
    expect(response.reduce((sum, line) => sum + line.rawContent.length, 0)).toBeLessThan(DIFF_CONTEXT.maximumResponseBytes)
    expect(new TextEncoder().encode(JSON.stringify(response)).length).toBeGreaterThan(DIFF_CONTEXT.maximumResponseBytes)
    getDiffContext.mockResolvedValue({ status: 'ok', data: response })
    const { state } = setup()
    await state.expand(1, 'down')
    expect(state.gaps.value[1]).toMatchObject({ count: 50, head: [], error: DIFF_CONTEXT_COPY.invalid })
  })

  it('shows explicit unavailability and rejects misaligned gap counts before IPC', async () => {
    const { state, file } = setup({ ...fixture(), context: null, contextUnavailableReason: 'Source exceeds limit' })
    expect(state.unavailableReason.value).toBe('Source exceeds limit')
    await state.expand(0, 'up')
    expect(getDiffContext).not.toHaveBeenCalled()
    file.value = { ...fixture(), context: { ...context, newLineCount: context.newLineCount + 1 } }
    expect(state.unavailableReason.value).toBe(DIFF_CONTEXT_COPY.invalidSnapshot)
    expect(state.gaps.value).toHaveLength(0)
  })
})
