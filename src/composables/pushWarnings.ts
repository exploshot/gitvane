import { isRecord } from '@/composables/validation'
import { PUSH_WARNING_COPY } from '@/constants/pushWarnings'

export function pushWarningMessages(outcome: unknown): string[] | null {
  if (!isRecord(outcome) || !Array.isArray(outcome.warnings)) return null
  const messages: string[] = []
  for (const warning of outcome.warnings) {
    if (!isRecord(warning) || !isRecord(warning.ignoredHook) || typeof warning.ignoredHook.path !== 'string') return null
    messages.push(PUSH_WARNING_COPY.ignoredHook(warning.ignoredHook.path))
  }
  return messages
}
