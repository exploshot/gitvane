import type { IpcError } from '@/types/generated/bindings'

export function errorMessage(reason: unknown, fallback: string): string
export function errorMessage(reason: unknown, fallback: string | null): string | null
export function errorMessage(reason: unknown, fallback: string | null): string | null {
  return reason instanceof Error ? reason.message : fallback
}

export function toIpcError(reason: unknown, fallback: string): IpcError {
  return { code: 'ipc', message: errorMessage(reason, fallback) }
}
