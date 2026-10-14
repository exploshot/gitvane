import { ISSUE_HOVER } from '@/constants/issueHover'

export const COMMIT_HOVER = {
  delayMs: ISSUE_HOVER.delayMs,
  closeDelayMs: ISSUE_HOVER.closeDelayMs,
  pinAfterMs: 3000,
  bodyMaxHeightPx: 144,
} as const

export const COMMIT_HOVER_KEYS = { shortcut: 'Alt+ArrowDown', dismiss: 'Escape' } as const

export const COMMIT_HOVER_COPY = {
  label: 'Commit details',
  author: 'Author',
  committer: 'Committer',
  date: 'Date',
  commit: 'Commit',
  parents: 'Parents',
  refs: 'Refs and tags',
  linkedIssue: 'Linked issue',
  pinned: 'Pinned commit details',
  copyRef: 'Copy ref',
  copyIssue: 'Copy issue ID',
  copied: 'Copied',
  copyFailed: 'Could not copy',
  invalidDate: 'Date unavailable',
  rootCommit: 'Root commit',
} as const

export function commitHovercardId(sha: string): string { return `commit-hovercard-${sha}` }
