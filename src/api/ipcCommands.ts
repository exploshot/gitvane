import { commands as generatedCommands } from '@/types/generated/bindings'
import { SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { isBindingsOutOfDate, toIpcError } from '@/utils/ipcError'
import type { IpcError } from '@/types/generated/bindings'

type FailureHandler = (error: IpcError) => void
type FailureObserver = (args: readonly unknown[]) => FailureHandler

let observer: FailureObserver | null = null

export function setIpcFailureObserver(next: FailureObserver): void {
  observer = next
}

function classifiedFailure(reason: unknown): IpcError | null {
  if (typeof reason === 'object' && reason !== null && 'code' in reason
    && 'message' in reason && typeof reason.code === 'string' && typeof reason.message === 'string') {
    if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(reason.code)) {
      return { code: reason.code as IpcError['code'], message: reason.message }
    }
    if (reason.code === 'ipc') {
      const classified = toIpcError(reason.message, SHELL_COPY.ipcFailed)
      return isBindingsOutOfDate(classified) ? classified : null
    }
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
      const handler = observer?.(args) ?? null
      let result: Promise<unknown>
      try {
        result = Promise.resolve(command(...args))
      } catch (reason: unknown) {
        notifyFailure(handler, reason)
        return Promise.reject(reason)
      }
      return result.then(value => {
        if (typeof value === 'object' && value !== null && 'status' in value
          && value.status === 'error' && 'error' in value) notifyFailure(handler, value.error)
        return value
      }, (reason: unknown) => {
        notifyFailure(handler, reason)
        throw reason
      })
    }
  },
})
