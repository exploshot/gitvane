export const FEEDBACK_COPY = {
  title: 'Send feedback',
  anonymous: 'Send anonymously',
  anonymousHint: 'GitVane sends this without your email address.',
  email: 'Email address',
  summary: 'Summary',
  description: 'Description',
  type: 'Type',
  loading: 'Loading feedback form…',
  retry: 'Reload form',
  send: 'Send feedback',
  sending: 'Sending…',
  close: 'Close',
  privacy: 'Only the fields you enter are sent to YouTrack. Repository paths, logs and diagnostics are not included.',
  failed: 'Could not reach the feedback service. Your draft is retained.',
  uncertain: 'Submission could not be confirmed. It may have reached YouTrack. Check your email before submitting again.',
  invalidEmail: 'Enter a valid email address, or send anonymously.',
  received: 'Thanks, feedback received',
  receivedWithId: (id: string) => `Thanks, feedback received: ${id}`,
  successKey: 'feedback:success',
} as const

export const FEEDBACK_LIMITS = { email: 254, summary: 255, description: 32768 } as const
export const FEEDBACK_ANONYMOUS_DEFAULT = true
export const FEEDBACK_DEFAULT_KIND = 'Question'
export const FEEDBACK_EMAIL_PATTERN = /^[^\s@]+@[^\s@]+$/
