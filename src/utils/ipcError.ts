import type { IpcError } from '@/types/generated/bindings'
import { IPC_CONTRACT_COPY, IPC_CONTRACT_MISMATCH_PATTERNS, IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { REPOSITORY_PROVIDER_LEASE_BUSY_CODE } from '@/constants/savedPrViews'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'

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
  return ipcErrorCode(reason) === IPC_JOB_CANCELLED_ERROR_CODE
}

export function isJobSuperseded(reason: unknown): boolean {
  return ipcErrorCode(reason) === IPC_JOB_SUPERSEDED_ERROR_CODE
}

export function isPendingOperation(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  return code === INDEX_BUSY_ERROR_CODE || code === REPOSITORY_PROVIDER_LEASE_BUSY_CODE
    || code === CREDENTIAL_STORE_UNAVAILABLE_CODE || code === IPC_JOB_CANCELLED_ERROR_CODE
    || code === IPC_JOB_SUPERSEDED_ERROR_CODE
}

export function toIpcError(reason: unknown, fallback: string): IpcError {
  if (isJobCancelled(reason)) return { code: IPC_JOB_CANCELLED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isJobSuperseded(reason)) return { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: errorMessage(reason, fallback) }
  if (isSchedulerSaturated(reason) && typeof reason.message === 'string') {
    return { code: 'scheduler_saturated', message: reason.message }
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

export function isSchedulerSaturated(error: unknown): error is { code: 'scheduler_saturated'; message: string } {
  return typeof error === 'object' && error !== null && 'code' in error && error.code === 'scheduler_saturated'
    && 'message' in error && typeof error.message === 'string'
}
