export const REPOSITORY_REFRESH = { intervalMs: 2_000, tokenPattern: /^[a-f0-9]{40}$/ } as const
export const REFRESH_COPY = {
  updating: 'Updating repository…',
  failed: 'Automatic refresh failed. The displayed repository state may be out of date.',
  invalid: 'The application returned an invalid repository change token.',
  retry: 'Retry refresh',
} as const
