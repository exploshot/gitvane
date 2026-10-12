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
  attachments: 'Optional attachments',
  screenshot: 'Attach screenshot of the current view',
  screenshotProgress: 'Capturing feedback screenshot',
  imagesProgress: 'Validating feedback images',
  logsProgress: 'Loading redacted feedback logs',
  images: 'Add your images',
  imageHint: 'Choose images, paste them, or drop them here. PNG, JPEG, or WebP.',
  logs: 'Attach logs',
  logPreview: 'Redacted log preview',
  removeAttachment: (name: string) => `Remove ${name}`,
  imageLimit: 'Too many attachments. Remove one before adding another.',
  fileLimit: 'An image exceeds the 5 MiB file limit.',
  logLimit: 'Logs exceed the 1 MiB limit.',
  totalLimit: 'Attachments exceed the 15 MiB total limit.',
  imageReadFailed: 'Could not read the selected image.',
  screenshotFailed: 'Could not capture the current view.',
  logsFailed: 'Could not load the redacted logs.',
  submitProgress: 'Sending feedback attachments',
  privacy: 'Only the fields and attachments you choose are sent to YouTrack. Logs are redacted and previewed before sending; repository paths and names may appear.',
  failed: 'Could not reach the feedback service. Your draft is retained.',
  uncertain: 'Submission could not be confirmed. It may have reached YouTrack. Check your email before submitting again.',
  invalidEmail: 'Enter a valid email address, or send anonymously.',
  received: 'Thanks, feedback received',
  receivedWithId: (id: string) => `Thanks, feedback received: ${id}`,
  successKey: 'feedback:success',
} as const

export const FEEDBACK_LIMITS = {
  email: 254, summary: 255, description: 32768,
  attachments: 5, fileBytes: 5 * 1024 * 1024, totalBytes: 15 * 1024 * 1024,
  logBytes: 1024 * 1024,
} as const
export const FEEDBACK_ANONYMOUS_DEFAULT = true
export const FEEDBACK_DEFAULT_KIND = 'Question'
export const FEEDBACK_EMAIL_PATTERN = /^[^\s@]+@[^\s@]+$/
export const FEEDBACK_IMAGE_ACCEPT = 'image/png,image/jpeg,image/webp'
export const FEEDBACK_PASTED_IMAGE_NAME = 'pasted-image'
export const FEEDBACK_IMAGE_EXTENSIONS = {
  'image/png': '.png',
  'image/jpeg': '.jpeg',
  'image/webp': '.webp',
} as const
export const FEEDBACK_CAPTURE_PAINT_FRAMES = 2
