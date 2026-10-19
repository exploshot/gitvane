import { defineStore } from 'pinia'

import { FEEDBACK_COPY } from '@/constants/feedback'
import { useMessagesStore } from '@/stores/messages'

export type FeedbackOperation = 'load' | 'submit' | 'screenshot' | 'logs' | 'images'

export function feedbackFailureKey(operation: FeedbackOperation): string {
  return `feedback:${operation}`
}

export const useFeedbackStore = defineStore('feedback', {
  state: () => ({ successCount: 0 }),
  actions: {
    reportFailure(failure: string, operation: 'load' | 'submit', retry?: () => Promise<void>): void {
      useMessagesStore().add({ key: feedbackFailureKey(operation), severity: 'error',
        source: FEEDBACK_COPY.title, text: failure,
        action: retry === undefined ? undefined : { label: FEEDBACK_COPY.retry, run: retry } })
    },
    reportInvalidEmail(): void {
      useMessagesStore().add({ key: 'feedback:invalid-email', severity: 'error',
        source: FEEDBACK_COPY.title, text: FEEDBACK_COPY.invalidEmail })
    },
    reportAttachmentFailure(message: string, operation: 'screenshot' | 'logs' | 'images'): void {
      useMessagesStore().add({ key: feedbackFailureKey(operation), severity: 'error',
        source: FEEDBACK_COPY.title, text: message })
    },
    reportSuccess(issueId: string | null): void {
      this.successCount += 1
      useMessagesStore().dismissKey(feedbackFailureKey('submit'))
      useMessagesStore().add({ key: `${FEEDBACK_COPY.successKey}:${this.successCount}`, severity: 'info',
        source: FEEDBACK_COPY.title,
        text: issueId === null ? FEEDBACK_COPY.received : FEEDBACK_COPY.receivedWithId(issueId) })
    },
  },
})
