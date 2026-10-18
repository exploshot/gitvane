import { isRecord } from '@/composables/validation'
import { FULL_OID_PATTERN } from '@/constants/oid'
import { PUSH_WARNING_COPY } from '@/constants/pushWarnings'
import type { PushOutcome } from '@/types/generated/bindings'

const validOid = (value: unknown): value is string => typeof value === 'string' && FULL_OID_PATTERN.test(value)

export function isPushOutcome(value: unknown, remoteName: string, branchName: string): value is PushOutcome {
  return isRecord(value) && value.remoteName === remoteName && value.branchName === branchName
    && validOid(value.localOid) && (value.advertisedRemoteOid === null || validOid(value.advertisedRemoteOid))
    && Array.isArray(value.warnings) && validOid(value.remoteOid)
}

export function pushWarningMessages(outcome: unknown): string[] | null {
  if (!isRecord(outcome) || !Array.isArray(outcome.warnings)) return null
  const messages: string[] = []
  for (const warning of outcome.warnings) {
    if (warning === 'trackingRefStale') {
      messages.push(PUSH_WARNING_COPY.trackingRefStale)
    } else if (isRecord(warning) && isRecord(warning.ignoredHook) && typeof warning.ignoredHook.path === 'string') {
      messages.push(PUSH_WARNING_COPY.ignoredHook(warning.ignoredHook.path))
    } else {
      return null
    }
  }
  return messages
}
