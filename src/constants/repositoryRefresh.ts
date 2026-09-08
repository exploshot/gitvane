export const REPOSITORY_REFRESH = {
  intervalMs: 15_000,
  reconciliationMs: 60_000,
  tokenPattern: /^[a-f0-9]{40}$/,
} as const

export function isRepositoryChangeToken(value: unknown): value is string {
  return typeof value === 'string' && REPOSITORY_REFRESH.tokenPattern.test(value)
}
export const REFRESH_COPY = {
  updating: 'Updating repository…',
  failed: 'Automatic refresh failed. The displayed repository state may be out of date.',
  invalid: 'The application returned an invalid repository change token.',
  retry: 'Retry refresh',
} as const
