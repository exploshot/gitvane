import type { IpcError } from '@/types/generated/bindings'

export type IndexedHistoryError = Omit<IpcError, 'code'> & { code: string }
