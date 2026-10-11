export const MESSAGE_LIMIT = 100
export const MESSAGE_DEDUPE_WINDOW_MS = 30_000

export const MESSAGE_COPY = {
  heading: 'Messages',
  operationSource: 'Operation',
  backgroundSource: 'Background task',
  trigger: 'Messages',
  empty: 'No messages',
  clear: 'Clear all',
  dismiss: 'Dismiss message',
  copy: 'Copy detail',
  copyFailed: 'Could not copy detail',
  repeated: (count: number) => `Repeated ${count} times`,
  unread: (errors: number, warnings: number, infos: number) => `${errors} errors, ${warnings} warnings, ${infos} information messages unread`,
  timestamp: (value: number) => new Date(value).toLocaleString(),
} as const
