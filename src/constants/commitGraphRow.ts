export const COMMIT_ROW_KEYS = {
  focusRefs: 'ArrowRight',
  focusCommit: 'ArrowLeft',
} as const

export const COMMIT_ROW_COPY = {
  refs: (labels: string) => `Refs ${labels}`,
  author: (name: string) => `Author ${name}`,
  commit: (shortSha: string) => `Commit ${shortSha}`,
  name: (parts: readonly string[]) => parts.join(', '),
} as const
