import { defineStore } from 'pinia'

import { FEEDBACK_COPY } from '@/constants/feedback'
import { useMessagesStore } from '@/stores/messages'

export const useFeedbackStore = defineStore('feedback', {
  state: () => ({ successCount: 0 }),
  actions: {
    reportFailure(failure: string): void {
      useMessagesStore().add({ key: `feedback:${failure}`, severity: 'error',
        source: FEEDBACK_COPY.title, text: failure })
    },
    reportInvalidEmail(): void {
      useMessagesStore().add({ key: 'feedback:invalid-email', severity: 'error',
        source: FEEDBACK_COPY.title, text: FEEDBACK_COPY.invalidEmail })
    },
    reportAttachmentFailure(message: string): void {
      useMessagesStore().add({ key: `feedback:attachment:${message}`, severity: 'error',
        source: FEEDBACK_COPY.title, text: message })
    },
    reportSuccess(issueId: string | null): void {
      this.successCount += 1
      useMessagesStore().add({ key: `${FEEDBACK_COPY.successKey}:${this.successCount}`, severity: 'info',
        source: FEEDBACK_COPY.title,
        text: issueId === null ? FEEDBACK_COPY.received : FEEDBACK_COPY.receivedWithId(issueId) })
    },
  },
})
