import type { IpcError, Result } from '@/types/generated/bindings'
import { IPC_CONTRACT_COPY, IPC_CONTRACT_MISMATCH_PATTERNS, IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_QUEUE_DEADLINE_ERROR_CODE,
  IPC_JOB_SUPERSEDED_ERROR_CODE, IPC_TRANSIENT_WAIT_DEADLINE_MS } from '@/constants/ipcContract'
import { isSuperseded } from '@/utils/superseded'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { REF_CHANGE_RECAPTURE } from '@/constants/indexedHistory'
import { isCredentialPending, isRepositoryChangeCode, isRetryableTransient, isSchedulerSaturated as isSchedulerSaturatedCode,
  isTransientBusy as isBusyCode, isJobCancelledCode, isJobSupersededCode, transientErrorCode,
  TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

export function errorMessage(reason: unknown, fallback: string): string
export function errorMessage(reason: unknown, fallback: string | null): string | null
export function errorMessage(reason: unknown, fallback: string | null): string | null {
  if (reason instanceof Error) return reason.message
  if (typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string' && reason.message.length > 0) return reason.message
  return fallback
}

export function ipcErrorCode(reason: unknown): string | undefined {
  return transientErrorCode(reason)
}

export function isJobCancelled(reason: unknown): boolean {
  return isJobCancelledCode(reason)
}

export function isJobSuperseded(reason: unknown): boolean {
  return isJobSupersededCode(reason) || isSuperseded(reason)
}

export function isPendingOperation(reason: unknown): boolean {
  return isCredentialPending(reason)
}

export function isNonFailureOperation(reason: unknown): boolean {
  return isPendingOperation(reason) || isJobCancelled(reason) || isJobSuperseded(reason)
}

export function isTransientBusy(reason: unknown): boolean {
  return isBusyCode(reason)
}

export interface TransientRetryOptions {
  retryRepositoryChange?: boolean
  retrySchedulerSaturated?: boolean
  wait?: () => boolean
  onRetry?: () => void
}

export function transientRetryDelayMs(attempt: number): number {
  return attempt >= TRANSIENT_READ_RETRY.attempts ? TRANSIENT_READ_RETRY.waitDelayMs
    : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)
}

export function refChangeRecaptureDelayMs(attempt: number): number {
  return Math.min(REF_CHANGE_RECAPTURE.maxDelayMs,
    REF_CHANGE_RECAPTURE.initialDelayMs * REF_CHANGE_RECAPTURE.multiplier ** (attempt - 1))
}

export function refChangeRecaptureExhausted(attempts: number): boolean {
  return attempts >= REF_CHANGE_RECAPTURE.maxAttempts
}

function retriesTransient(reason: unknown, attempt: number, options: TransientRetryOptions): boolean {
  return !isCredentialPending(reason) && isRetryableTransient(reason)
    && !(options.retryRepositoryChange === false && isRepositoryChangeCode(ipcErrorCode(reason)))
    && !(options.retrySchedulerSaturated === false && isSchedulerSaturatedCode(reason))
    && (options.wait !== undefined || attempt < TRANSIENT_READ_RETRY.attempts)
}

export function abandonedWait<T>(): Result<T, IpcError> {
  return { status: 'error', error: { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: IPC_CONTRACT_COPY.waitAbandoned } }
}

export function waitDeadlineExceeded<T>(): Result<T, IpcError> {
  return { status: 'error', error: { code: IPC_JOB_QUEUE_DEADLINE_ERROR_CODE, message: IPC_CONTRACT_COPY.waitDeadlineExceeded } }
}

export function transientWaitExpired(startedAt: number): boolean {
  return Date.now() - startedAt >= IPC_TRANSIENT_WAIT_DEADLINE_MS
}

export async function retryTransientRead<T>(read: () => Promise<Result<T, IpcError>>,
  options: TransientRetryOptions = {}): Promise<Result<T, IpcError>> {
  const startedAt = Date.now()
  for (let attempt = 1; ; attempt += 1) {
    if (options.wait !== undefined && !options.wait()) return abandonedWait()
    if (options.wait !== undefined && transientWaitExpired(startedAt)) return waitDeadlineExceeded()
    try {
      const result = await read()
      if (result.status !== 'error' || !retriesTransient(result.error, attempt, options)) return result
    } catch (reason: unknown) {
      if (!retriesTransient(reason, attempt, options)) throw reason
    }
    options.onRetry?.()
    await new Promise<void>(resolve => setTimeout(resolve, transientRetryDelayMs(attempt)))
  }
}

export function toIpcError(reason: unknown, fallback: string): IpcError {
  if (isJobCancelled(reason)) return { code: IPC_JOB_CANCELLED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isJobSuperseded(reason)) return { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isRetryableTransient(reason)) {
    const nested = typeof reason === 'object' && reason !== null && 'ipcError' in reason ? reason.ipcError : null
    const code = typeof reason === 'string' ? reason : transientErrorCode(reason)
    return { code: code as IpcError['code'],
      message: errorMessage(reason, errorMessage(nested, fallback)) }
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

export function isSchedulerSaturated(error: unknown): error is { code: typeof TRANSIENT_ERROR_CODE.schedulerSaturated; message: string } {
  return isSchedulerSaturatedCode(error) && typeof error === 'object' && error !== null
    && 'message' in error && typeof error.message === 'string'
}
