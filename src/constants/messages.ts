export const MESSAGE_LIMIT = 100
export const MESSAGE_DEDUPE_WINDOW_MS = 30_000
export const MESSAGE_CLIPBOARD_FAILURE_KEY = 'messages:clipboard'
export const REPOSITORY_METADATA_CHANGED_CODE = 'repository_metadata_changed'

export const MESSAGE_COPY = {
  heading: 'Messages',
  operationSource: 'Operation',
  trigger: 'Messages',
  empty: 'No messages',
  clear: 'Clear all',
  dismiss: 'Dismiss message',
  copy: 'Copy detail',
  copyFailed: 'Could not copy detail',
  runtimeSource: 'Application',
  runtimeFailure: 'An unexpected application error occurred.',
  repositoryMetadataChanged: 'The repository changed on disk; reopen it.',
  repositorySource: (source: string, label: string) => `${source} · ${label}`,
  leaseReinitialized: 'A copied repository lease record was reinitialized.',
  leaseBackup: 'The previous record was saved at',
  repeated: (count: number) => `Repeated ${count} times`,
  more: (count: number) => `+${count} more`,
  unread: (errors: number, warnings: number, infos: number) => `${errors} errors, ${warnings} warnings, ${infos} information messages unread`,
  timestamp: (value: number) => new Date(value).toLocaleString(),
} as const
