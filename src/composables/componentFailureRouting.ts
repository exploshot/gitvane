import type { IpcError } from '@/types/generated/bindings';

export function schedulerFailureMessage(error: IpcError | null): string | null {
  return error?.message ?? null
}
