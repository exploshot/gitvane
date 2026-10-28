import { computed, nextTick, onScopeDispose, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { isByteArray, isRecord as record } from '@/composables/validation'
import { MAX_LINE_NUMBER } from '@/constants/diff'
import { DIFF_CONTEXT, DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import type { DiffContextDirection, DiffContextGap } from '@/constants/diffContext'
import { commandsForOwner } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { isJobSuperseded, retryTransientRead, toIpcError } from '@/utils/ipcError'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { isSuperseded } from '@/utils/superseded'
import { ephemeralJobId } from '@/utils/jobId'
import type { DiffContext, DiffFile, DiffLine } from '@/types/generated/bindings'

const DIFF_CONTEXT_JOB_PREFIX = 'diff-context:'

function lineNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_LINE_NUMBER
}

export function isDiffContext(value: unknown): value is DiffContext {
  if (!record(value) || typeof value.id !== 'string' || value.id.length === 0
    || !lineNumber(value.oldLineCount) || !lineNumber(value.newLineCount)
    || !(value.oldPathBytes === null || isByteArray(value.oldPathBytes))
    || !(value.newPathBytes === null || isByteArray(value.newPathBytes))
    || value.oldPathBytes === null && value.newPathBytes === null || !record(value.target)) return false
  return value.target.kind === 'workdirToIndex' || value.target.kind === 'indexToHead'
    || value.target.kind === 'treeToTree' && typeof value.target.oldSha === 'string'
    && typeof value.target.newSha === 'string'
    || value.target.kind === 'emptyTreeToTree' && typeof value.target.newSha === 'string'
}

function initialGaps(file: DiffFile, context: DiffContext): DiffContextGap[] | null {
  const gaps: DiffContextGap[] = []
  let oldStart = 1
  let newStart = 1
  for (let id = 0; id <= file.hunks.length; id += 1) {
    const hunk = file.hunks[id]
    if (hunk !== undefined && (![hunk.oldStart, hunk.oldLines, hunk.newStart, hunk.newLines].every(lineNumber)
      || hunk.oldLines > 0 && hunk.oldStart === 0 || hunk.newLines > 0 && hunk.newStart === 0)) return null
    const oldBoundary = hunk === undefined ? context.oldLineCount + 1 : hunk.oldStart + Number(hunk.oldLines === 0)
    const newBoundary = hunk === undefined ? context.newLineCount + 1 : hunk.newStart + Number(hunk.newLines === 0)
    const count = oldBoundary - oldStart
    if (count < 0 || count !== newBoundary - newStart
      || oldBoundary > context.oldLineCount + 1 || newBoundary > context.newLineCount + 1) return null
    gaps.push({ id, oldStart, newStart, count, head: [], tail: [], loading: false, error: null, errorCode: null,
      allowUp: id < file.hunks.length, allowDown: id > 0 })
    if (hunk !== undefined) {
      oldStart = oldBoundary + hunk.oldLines
      newStart = newBoundary + hunk.newLines
    }
  }
  return gaps
}

function contextLines(value: unknown, oldStart: number, newStart: number, count: number): value is DiffLine[] {
  if (!Array.isArray(value) || value.length !== count) return false
  let byteCount = 0
  let serializedBytes = 2
  const decoder = new TextDecoder('utf-8', { ignoreBOM: true })
  const encoder = new TextEncoder()
  for (let index = 0; index < value.length; index += 1) {
    const line: unknown = value[index]
    if (!record(line) || line.origin !== 'context' || line.oldLineno !== oldStart + index
      || line.newLineno !== newStart + index || typeof line.content !== 'string'
      || !Array.isArray(line.rawContent)) return false
    byteCount += line.rawContent.length
    if (byteCount > DIFF_CONTEXT.maximumResponseBytes || line.content.length > line.rawContent.length
      || !isByteArray(line.rawContent) || decoder.decode(Uint8Array.from(line.rawContent)) !== line.content) return false
    serializedBytes += Number(index > 0) + encoder.encode(JSON.stringify({ origin: line.origin,
      oldLineno: line.oldLineno, newLineno: line.newLineno, content: line.content, rawContent: line.rawContent })).length
    if (serializedBytes > DIFF_CONTEXT.maximumResponseBytes) return false
  }
  return true
}

function failure(reason: unknown): string {
  if (record(reason) && typeof reason.message === 'string' && reason.message.length > 0) return reason.message
  return DIFF_CONTEXT_COPY.failed
}

export function useDiffContext(
  file: Readonly<Ref<DiffFile | null | undefined>>,
  repoPath: Readonly<Ref<string | null>>,
  owner: object,
) {
  const commands = commandsForOwner(owner)
  const gaps = shallowRef<readonly DiffContextGap[]>([])
  const unavailableReason = shallowRef<string | null>(null)
  const backgroundTasks = useBackgroundTasksStore()
  backgroundTasks.observeNotices(() => unavailableReason.value, message => {
    const path = repoPath.value
    const current = file.value
    if (message === null || path === null || current === null || current === undefined) return []
    return [{ kind: 'warning', start: { kind: 'component-progress', repoPath: path,
      subject: DIFF_CONTEXT_COPY.unavailable, identityKey: current.newPath ?? current.oldPath }, message }]
  }, { flush: 'sync' })
  let original: readonly DiffContextGap[] = []
  let generation = 0
  const requests = new Map<number, { cancelled: boolean }>()
  const hasExpanded = computed(() => gaps.value.some(gap => gap.head.length + gap.tail.length > 0))
  const identity = computed(() => {
    const current = file.value
    return JSON.stringify([repoPath.value, current?.oldPath, current?.newPath, current?.binary,
      current?.context, current?.contextUnavailableReason,
      current?.hunks.map(hunk => [hunk.header, hunk.oldStart, hunk.oldLines, hunk.newStart, hunk.newLines])])
  })

  function replace(id: number, update: (gap: DiffContextGap) => DiffContextGap): void {
    gaps.value = gaps.value.map(gap => gap.id === id ? update(gap) : gap)
  }

  watch(identity, () => {
    generation += 1
    requests.clear()
    original = []
    gaps.value = []
    unavailableReason.value = null
    const next = file.value
    if (next === null || next === undefined || repoPath.value === null || next.binary || next.hunks.length === 0) return
    if (next.context === null || next.context === undefined) {
      const message = next.contextUnavailableReason ?? DIFF_CONTEXT_COPY.unavailable
      unavailableReason.value = message
      return
    }
    if (!isDiffContext(next.context)) {
      unavailableReason.value = DIFF_CONTEXT_COPY.invalidSnapshot
      return
    }
    const initial = initialGaps(next, next.context)
    if (initial === null) {
      unavailableReason.value = DIFF_CONTEXT_COPY.invalidSnapshot
      return
    }
    original = initial
    gaps.value = initial
  }, { immediate: true, flush: 'sync' })

  async function expand(id: number, direction: DiffContextDirection): Promise<void> {
    const gap = gaps.value.find(item => item.id === id)
    const path = repoPath.value
    const context = file.value?.context
    if (gap === undefined || path === null || context === null || context === undefined || gap.count <= 0
      || requests.has(id) || direction !== 'up' && direction !== 'down'
      || direction === 'up' && !gap.allowUp || direction === 'down' && !gap.allowDown) return
    const currentGeneration = generation
    const request = { cancelled: false }
    requests.set(id, request)
    const current = () => currentGeneration === generation && requests.get(id) === request && !request.cancelled
    const count = Math.min(DIFF_CONTEXT.linesPerRequest, gap.count)
    const offset = direction === 'up' ? gap.count - count : 0
    const oldStart = gap.oldStart + offset
    const newStart = gap.newStart + offset
    try {
      replace(id, item => ({ ...item, loading: true, job: null, error: null, errorCode: null,
        submitted: false, direction }))
      const result = await retryTransientRead(async () => {
        const job = await ephemeralJobId(DIFF_CONTEXT_JOB_PREFIX, [path, context, oldStart, newStart, count])
        if (!current()) return { status: 'error' as const,
          error: { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: DIFF_CONTEXT_COPY.failed } }
        replace(id, item => ({ ...item, job, submitted: false }))
        return commands.getDiffContext(path, { context, oldStart, newStart, count }, job)
      }, { wait: current })
      if (!current() || isSuperseded(result)) return
      if (result.status === 'ok') {
        replace(id, item => ({ ...item, submitted: true }))
        await nextTick()
        if (!current()) return
      }
      if (result.status === 'error') {
        if (!isJobSuperseded(result.error)) replace(id, item => ({ ...item,
          error: failure(result.error), errorCode: result.error.code }))
        return
      }
      if (result.status !== 'ok' || !contextLines(result.data, oldStart, newStart, count)) {
        replace(id, item => ({ ...item, error: DIFF_CONTEXT_COPY.invalid, errorCode: 'validation' }))
        return
      }
      replace(id, item => ({ ...item, count: item.count - count,
        oldStart: item.oldStart + (direction === 'down' ? count : 0),
        newStart: item.newStart + (direction === 'down' ? count : 0),
        head: direction === 'down' ? [...item.head, ...result.data] : item.head,
        tail: direction === 'up' ? [...result.data, ...item.tail] : item.tail }))
    } catch (reason: unknown) {
      if (current() && !isJobSuperseded(reason)) {
        const error = toIpcError(reason, DIFF_CONTEXT_COPY.failed)
        replace(id, item => ({ ...item, error: error.message, errorCode: error.code }))
      }
    } finally {
      if (currentGeneration === generation && requests.get(id) === request) {
        requests.delete(id)
        replace(id, item => ({ ...item, loading: false, job: null }))
      }
    }
  }

  function showLess(id: number): void {
    const gap = original.find(item => item.id === id)
    if (gap === undefined) return
    const pending = requests.get(id)
    if (pending !== undefined) {
      pending.cancelled = true
      requests.delete(id)
    }
    replace(id, () => ({ ...gap, loading: false }))
  }

  function showLessAll(): void { for (const gap of original) showLess(gap.id) }

  onScopeDispose(() => { generation += 1; requests.clear() })
  return { gaps, expand, showLess, showLessAll, hasExpanded, unavailableReason }
}
