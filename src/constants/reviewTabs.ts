import { pluralize, pluralNoun } from '@/utils/pluralize'

export const GITHUB_CHANGED_FILES_LIMIT = 3_000
export const GITHUB_CHANGED_FILES_PAGE_SIZE = 100
export const GITHUB_CHANGED_FILES_PAGE_LIMIT = Math.ceil(GITHUB_CHANGED_FILES_LIMIT / GITHUB_CHANGED_FILES_PAGE_SIZE)
export const GITHUB_CHANGED_FILES_PAGE_CONCURRENCY = 4
export const REVIEW_RATE_LIMIT_RETRY_PATTERN = /retry in (\d+) seconds/i
export const REVIEW_RATE_LIMIT_PATTERN = /rate limit/i

export const REVIEW_TAB_COPY = {
  noSelection: 'No pull request selected.',
  noSelectionDetail: 'Pick a pull request from the inbox to review it here.',
  unavailable: 'This account is unavailable. Connect it from Pull requests, then retry this tab.',
  retry: 'Retry review',
  accounts: 'Manage accounts',
  refreshFailed: 'Could not refresh this pull request.',
  rateLimited: 'The provider rate limit was reached.',
  retryAt: (value: number) => `Retry at ${new Date(value).toLocaleTimeString()}.`,
  retryTimeUnknown: 'Retry when the provider rate limit resets.',
  filesTruncated: (count: number, github: boolean) => github
    ? `${pluralize(count, 'file')} ${pluralNoun(count, 'is', 'are')} not shown because GitHub lists at most ${GITHUB_CHANGED_FILES_LIMIT.toLocaleString()} files.`
    : `${pluralize(count, 'file')} ${pluralNoun(count, 'is', 'are')} not shown because the provider and local repository inventories differ.`,
  filesTruncatedMarker: (count: number) => `${pluralize(count, 'file')} not shown`,
}
export const REVIEW_JOB_LOG_BUSY_MAX_ATTEMPTS = 3
export const REVIEW_JOB_LOG_BUSY_BACKOFF_MS = 100
export const REVIEW_JOB_LOG_BUSY_RETRY_MULTIPLIER = 2
