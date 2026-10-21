import type { IpcError } from '@/types/generated/bindings'

export type IndexedHistoryError = Pick<IpcError, 'message' | 'refusal'> & { code: string }
