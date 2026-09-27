import type { IpcError } from '@/types/generated/bindings'

export function errorMessage(reason: unknown, fallback: string): string
export function errorMessage(reason: unknown, fallback: string | null): string | null
export function errorMessage(reason: unknown, fallback: string | null): string | null {
  if (reason instanceof Error) return reason.message
  if (typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string' && reason.message.length > 0) return reason.message
  return fallback
}

export function toIpcError(reason: unknown, fallback: string): IpcError {
  return { code: 'ipc', message: errorMessage(reason, fallback) }
}
