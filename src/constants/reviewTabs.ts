export const GITHUB_CHANGED_FILES_LIMIT = 3_000
export const GITHUB_CHANGED_FILES_PAGE_SIZE = 100
export const GITHUB_CHANGED_FILES_PAGE_LIMIT = Math.ceil(GITHUB_CHANGED_FILES_LIMIT / GITHUB_CHANGED_FILES_PAGE_SIZE)

export const REVIEW_TAB_COPY = {
  unavailable: 'This account is unavailable. Connect it from Pull requests, then retry this tab.',
  retry: 'Retry review',
  accounts: 'Manage accounts',
  refreshFailed: 'Could not refresh this pull request.',
  filesTruncated: (count: number, github: boolean) => github
    ? `${count} files are not shown because GitHub lists at most ${GITHUB_CHANGED_FILES_LIMIT.toLocaleString()} files.`
    : `${count} files are not shown because the provider and local repository inventories differ.`,
  filesTruncatedMarker: (count: number) => `${count} files not shown`,
}
