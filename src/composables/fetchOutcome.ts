import { isRecord } from '@/composables/validation'
import { FULL_OID_PATTERN } from '@/constants/oid'
import type { FetchOutcome } from '@/types/generated/bindings'

const validOid = (value: unknown): value is string => typeof value === 'string' && FULL_OID_PATTERN.test(value)
const isRefUpdate = (value: unknown): boolean => isRecord(value)
  && typeof value.refName === 'string' && validOid(value.oldOid) && validOid(value.newOid)

export const isFetchOutcome = (value: unknown, remoteName: string): value is FetchOutcome => isRecord(value)
  && value.remoteName === remoteName && Array.isArray(value.updates) && value.updates.every(isRefUpdate)
