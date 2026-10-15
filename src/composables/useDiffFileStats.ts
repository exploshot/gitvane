import { getCurrentScope, onScopeDispose, shallowRef, triggerRef } from 'vue'

import { errorMessage, isJobSuperseded } from '@/utils/ipcError'
import { sameDiffTarget } from '@/composables/useDiffTarget'
import { diffFilePath, fileDiffStats } from '@/composables/useDiffStats'
import { DIFF_COPY, MAX_LINE_NUMBER } from '@/constants/diff'
import { DIFF_FILE_STATS } from '@/constants/diffFileStats'
import { commands } from '@/api/ipcCommands'
import type { DiffFile, DiffFileStats, DiffFileSummary, DiffTarget } from '@/types/generated/bindings'

export type PathDiffFileStats =
  | Omit<Extract<DiffFileStats, { kind: 'ready' }>, 'oldBytes' | 'newBytes'>
  | Extract<DiffFileStats, { kind: 'unavailable' }>

let activeJobs = 0
const waitingScans = new Set<() => void>()

export function useDiffFileStats() {
  const stats = shallowRef<Record<string, PathDiffFileStats>>({})
  const updating = shallowRef<ReadonlySet<string>>(new Set())
  let generation = 0
  let queue: string[] = []
  let repository: string | null = null
  let target: DiffTarget = { kind: 'workdirToIndex' }
  let current = () => true
  let paused = false
  let timer: ReturnType<typeof setTimeout> | null = null
  const hydrated = new Set<string>()
  let identities = new Map<string, string>()

  function schedule(): void {
    waitingScans.add(pump)
    if (timer !== null) return
    timer = setTimeout(() => { timer = null; pump() }, 0)
  }
  function pump(): void {
    if (!current()) { stop(); return }
    if (paused || repository === null || queue.length === 0) return
    while (activeJobs < DIFF_FILE_STATS.workers && queue.length > 0) {
      const paths = queue.splice(0, DIFF_FILE_STATS.batchSize)
      const request = generation
      const repoPath = repository
      const requestedTarget = target
      activeJobs += 1
      void count(repoPath, requestedTarget, paths, request)
    }
  }
  async function count(repoPath: string, requestedTarget: DiffTarget, paths: string[], request: number): Promise<void> {
    try {
      const result = await commands.getDiffFileStats(repoPath, requestedTarget, paths)
      if (request !== generation || !current()) return
      if (result.status === 'error' && isJobSuperseded(result.error)) return
      const records: PathDiffFileStats[] = result.status === 'ok' && isStatsBatch(result.data, paths)
        ? result.data : paths.map(path => ({ kind: 'unavailable', path, reason: result.status === 'error' ? result.error.message : DIFF_FILE_STATS.invalid }))
      merge(records.filter(record => !hydrated.has(record.path)))
    } catch (reason: unknown) {
      if (request === generation && current() && !isJobSuperseded(reason)) {
        const message = errorMessage(reason, DIFF_FILE_STATS.failed)
        merge(paths.filter(path => !hydrated.has(path)).map(path => ({ kind: 'unavailable', path, reason: message })))
      }
    } finally {
      activeJobs -= 1
      for (const waiting of waitingScans) waiting()
    }
  }
  function merge(records: PathDiffFileStats[]): void {
    for (const record of records) {
      Object.defineProperty(stats.value, record.path, {
        value: record,
        writable: true,
        enumerable: true,
        configurable: true,
      })
    }
    if (records.length > 0) triggerRef(stats)
    const completed = new Set(records.map(record => record.path))
    updating.value = new Set([...updating.value].filter(path => !completed.has(path)))
  }
  function start(repoPath: string, nextTarget: DiffTarget, entries: readonly DiffFileSummary[], isCurrent: () => boolean = () => true, preserve = false): void {
    const sameTarget = sameDiffTarget(target, nextTarget)
    const canPreserve = preserve && repository === repoPath && sameTarget
    const retained = canPreserve ? stats.value : {}
    const previousIdentities = identities
    cancel()
    repository = repoPath
    target = { ...nextTarget }
    current = isCurrent
    const nextIdentities = new Map<string, string>()
    const entryPaths = entries.flatMap(entry => {
      const path = diffFilePath(entry)
      if (path !== null && entry.identity !== undefined && entry.identity !== null) nextIdentities.set(path, entry.identity)
      return path === null ? [] : [path]
    })
    const paths = new Set(entryPaths)
    stats.value = Object.fromEntries(Object.entries(retained).filter(([path, record]) =>
      record.kind === 'ready' && paths.has(path) && nextIdentities.has(path)
      && previousIdentities.get(path) === nextIdentities.get(path)))
    identities = nextIdentities
    queue = entryPaths.filter(path => !Object.hasOwn(stats.value, path))
    updating.value = new Set()
    if (queue.length > 0) schedule()
  }
  function prioritize(paths: readonly string[]): void {
    const pending = new Set(queue)
    const prioritized = paths.filter(path => pending.has(path))
    const visible = new Set(prioritized)
    queue = [...new Set(prioritized), ...queue.filter(path => !visible.has(path))]
  }
  function hydrate(file: DiffFile): void {
    const path = diffFilePath(file)
    if (path === null) return
    hydrated.add(path)
    queue = queue.filter(entry => entry !== path)
    merge([{ kind: 'ready', path, ...fileDiffStats(file), binary: file.binary }])
  }
  function pause(): void { paused = true }
  function resume(): void { paused = false; schedule() }
  function cancel(): void {
    generation += 1
    queue = []
    paused = false
    hydrated.clear()
    waitingScans.delete(pump)
    if (timer !== null) { clearTimeout(timer); timer = null }
  }
  function invalidate(): void {
    cancel()
    current = () => true
    updating.value = new Set(Object.keys(stats.value))
  }
  function stop(): void {
    cancel()
    repository = null
    identities.clear()
    stats.value = {}
    updating.value = new Set()
  }
  if (getCurrentScope()) onScopeDispose(stop)
  return { stats, updating, start, prioritize, hydrate, pause, resume, invalidate, stop }
}

function isStatsBatch(value: unknown, paths: readonly string[]): value is PathDiffFileStats[] {
  if (!Array.isArray(value) || value.length !== paths.length) return false
  const expected = new Set(paths)
  for (const record of value as unknown[]) {
    if (typeof record !== 'object' || record === null) return false
    const entry = record as Record<string, unknown>
    if (typeof entry.path !== 'string' || !expected.delete(entry.path)) return false
    if (entry.kind === 'unavailable') {
      if (typeof entry.reason !== 'string' || entry.reason.length === 0) return false
    } else if (entry.kind !== 'ready' || typeof entry.binary !== 'boolean'
      || !isCount(entry.additions) || !isCount(entry.deletions)) return false
  }
  return expected.size === 0
}

function isCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_LINE_NUMBER
}

export function isDiffFileSummaryArray(value: unknown): value is DiffFileSummary[] {
  if (!Array.isArray(value)) return false
  const paths = new Set<string>()
  return value.every((entry: unknown) => {
    if (typeof entry !== 'object' || entry === null) return false
    const record = entry as Record<string, unknown>
    if (!(record.oldPath === null || typeof record.oldPath === 'string')
      || !(record.newPath === null || typeof record.newPath === 'string')
      || typeof record.status !== 'string' || !Object.hasOwn(DIFF_COPY.statuses, record.status)
      || (record.identity !== undefined && record.identity !== null
        && (typeof record.identity !== 'string' || record.identity.length === 0))) return false
    const path = record.newPath ?? record.oldPath
    if (typeof path !== 'string' || path.length === 0 || paths.has(path)) return false
    paths.add(path)
    return true
  })
}
