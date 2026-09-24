import type { IpcError, Result } from '@/types/generated/bindings'

export class IpcApiError extends Error {
  constructor(readonly ipcError: IpcError) {
    super(ipcError.message)
  }
}

export function unwrapIpc<T>(
  result: Result<T, IpcError>,
  Ctor: new (error: IpcError) => IpcApiError = IpcApiError,
): T {
  if (result.status === 'error') throw new Ctor(result.error)
  return result.data
}
