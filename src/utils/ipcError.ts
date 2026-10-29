import type { IpcError, Result } from '@/types/generated/bindings'
import { IPC_BUSY_ERROR_CODES, IPC_CANCELLED_ERROR_CODE, IPC_CONTRACT_COPY, IPC_CONTRACT_MISMATCH_PATTERNS, IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE, IPC_SCHEDULER_SATURATED_ERROR_CODE, IPC_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { isSuperseded } from '@/utils/superseded'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'

export function errorMessage(reason: unknown, fallback: string): string
export function errorMessage(reason: unknown, fallback: string | null): string | null
export function errorMessage(reason: unknown, fallback: string | null): string | null {
  if (reason instanceof Error) return reason.message
  if (typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string' && reason.message.length > 0) return reason.message
  return fallback
}

export function ipcErrorCode(reason: unknown): string | undefined {
  if (typeof reason !== 'object' || reason === null) return undefined
  if ('code' in reason && typeof reason.code === 'string') return reason.code
  const nested = 'ipcError' in reason ? reason.ipcError : null
  return typeof nested === 'object' && nested !== null && 'code' in nested && typeof nested.code === 'string'
    ? nested.code : undefined
}

export function isJobCancelled(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  return code === IPC_JOB_CANCELLED_ERROR_CODE || code === IPC_CANCELLED_ERROR_CODE
}

export function isJobSuperseded(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  return code === IPC_JOB_SUPERSEDED_ERROR_CODE || code === IPC_SUPERSEDED_ERROR_CODE || isSuperseded(reason)
}

export function isPendingOperation(reason: unknown): boolean {
  return ipcErrorCode(reason) === CREDENTIAL_STORE_PENDING_CODE
}

export function isNonFailureOperation(reason: unknown): boolean {
  return isPendingOperation(reason) || isJobCancelled(reason) || isJobSuperseded(reason)
}

export function isTransientBusy(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  return code !== undefined && IPC_BUSY_ERROR_CODES.has(code)
}

export async function retryTransientRead<T>(read: () => Promise<Result<T, IpcError>>,
  onRetry?: () => void): Promise<Result<T, IpcError>> {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const result = await read()
      if (result.status !== 'error' || !isTransientBusy(result.error)
        || attempt >= TRANSIENT_READ_RETRY.attempts) return result
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || attempt >= TRANSIENT_READ_RETRY.attempts) throw reason
    }
    onRetry?.()
    await new Promise<void>(resolve => setTimeout(resolve,
      TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)))
  }
}

export function toIpcError(reason: unknown, fallback: string): IpcError {
  if (isJobCancelled(reason)) return { code: IPC_JOB_CANCELLED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isJobSuperseded(reason)) return { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isSchedulerSaturated(reason) && typeof reason.message === 'string') {
    return { code: IPC_SCHEDULER_SATURATED_ERROR_CODE, message: reason.message }
  }
  const message = errorMessage(reason, fallback)
  const contractMessage = typeof reason === 'string' ? reason : message
  if ((reason instanceof Error || typeof reason === 'string')
    && IPC_CONTRACT_MISMATCH_PATTERNS.some(pattern => pattern.test(contractMessage))) {
    return { code: 'ipc', message: IPC_CONTRACT_COPY.recovery }
  }
  return { code: 'ipc', message }
}

export function isBindingsOutOfDate(error: IpcError): boolean {
  return error.code === 'ipc' && error.message === IPC_CONTRACT_COPY.recovery
}

export function isSchedulerSaturated(error: unknown): error is { code: typeof IPC_SCHEDULER_SATURATED_ERROR_CODE; message: string } {
  return typeof error === 'object' && error !== null && 'code' in error && error.code === IPC_SCHEDULER_SATURATED_ERROR_CODE
    && 'message' in error && typeof error.message === 'string'
}
