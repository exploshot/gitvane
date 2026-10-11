import { commands as generatedCommands } from '@/types/generated/bindings'
import { SHELL_COPY } from '@/constants/copy'
import { isBindingsOutOfDate, toIpcError } from '@/utils/ipcError'
import type { IpcError, JobId } from '@/types/generated/bindings'
import { supersededJob } from '@/utils/jobSupersession'
import type { Superseded } from '@/utils/superseded'

export { isSuperseded } from '@/utils/superseded'

type FailureHandler = (error: IpcError) => void
type FailureObserver = (args: readonly unknown[]) => FailureHandler

let observer: FailureObserver | null = null
const SUPERSEDED: Superseded = { status: 'superseded' }
const JOB_READ_COMMANDS = new Set([
  'getRepositoryStatus', 'listDiffFiles', 'getDiffFile', 'getDiffContext',
  'getReviewFileDiff', 'getCommitGraphPage', 'searchHistory',
  'listSubmodules', 'inspectSubmodule', 'listSubtrees', 'listStashes', 'getHistorySize',
  'listLocalPullRequests', 'getGraphDateMap', 'getGraphDateSelection', 'getGraphHeatRange',
])
const jobReads = new Map<string, { job: JobId; supersede: () => void }>()

function readJob(args: unknown[]): JobId | null {
  const candidate = args.at(-1)
  if (typeof candidate !== 'object' || candidate === null || !('queryKey' in candidate)
    || !('sequence' in candidate) || typeof candidate.queryKey !== 'string'
    || typeof candidate.sequence !== 'number') return null
  return candidate as JobId
}

export function setIpcFailureObserver(next: FailureObserver): void {
  observer = next
}

function classifiedFailure(reason: unknown): IpcError | null {
  if (typeof reason === 'object' && reason !== null && 'code' in reason
    && 'message' in reason && typeof reason.code === 'string' && typeof reason.message === 'string') {
    if (reason.code === 'ipc') {
      const classified = toIpcError(reason.message, SHELL_COPY.ipcFailed)
      return isBindingsOutOfDate(classified) ? classified : null
    }
    if (reason.code === 'scheduler_saturated') return reason as IpcError
  }
  const classified = toIpcError(reason, SHELL_COPY.ipcFailed)
  return isBindingsOutOfDate(classified) ? classified : null
}

function notifyFailure(handler: FailureHandler | null, reason: unknown): void {
  const error = classifiedFailure(reason)
  if (handler !== null && error !== null) handler(error)
}

export const commands: typeof generatedCommands = new Proxy(generatedCommands, {
  get(target, property, receiver) {
    const command = Reflect.get(target, property, receiver)
    if (typeof command !== 'function') return command
    return (...args: unknown[]) => {
      const job = typeof property === 'string' && JOB_READ_COMMANDS.has(property) ? readJob(args) : null
      const key = job === null ? null : JSON.stringify([property, args.slice(0, -1)])
      const previous = key === null ? undefined : jobReads.get(key)
      if (previous !== undefined) {
        previous.supersede()
        supersededJob.value = previous.job
        void generatedCommands.cancelJob({ job: previous.job, reason: 'requestedByUser' }).catch(() => undefined)
      }
      const handler = observer?.(args) ?? null
      let resolveSuperseded: ((value: Superseded) => void) | null = null
      const superseded = new Promise<Superseded>(resolve => { resolveSuperseded = resolve })
      const entry = job === null ? null : { job, supersede: () => resolveSuperseded?.(SUPERSEDED) }
      if (key !== null && entry !== null) jobReads.set(key, entry)
      let result: Promise<unknown>
      try {
        result = Promise.resolve(command(...args))
      } catch (reason: unknown) {
        if (key !== null && jobReads.get(key) === entry) jobReads.delete(key)
        notifyFailure(handler, reason)
        return Promise.reject(reason)
      }
      const observed = result.then(value => {
        if (key !== null && jobReads.get(key) !== entry) return SUPERSEDED
        if (typeof value === 'object' && value !== null && 'status' in value
          && value.status === 'error' && 'error' in value) notifyFailure(handler, value.error)
        return value
      }, (reason: unknown) => {
        if (key !== null && jobReads.get(key) !== entry) return SUPERSEDED
        notifyFailure(handler, reason)
        throw reason
      })
      const settled = Promise.race([observed, superseded])
      if (key !== null && entry !== null) {
        void settled.finally(() => { if (jobReads.get(key) === entry) jobReads.delete(key) }).catch(() => undefined)
      }
      return settled
    }
  },
})
