import type { ReviewDraftVerdictDto } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const REVIEW_DRAFT_SAVE_DELAY_MS = 800
export const REVIEW_DRAFT_TIMESTAMP_MS = 1_000
export const REVIEW_DRAFT_SAVED_TIME_FORMAT: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit' }
export const MAX_REVIEW_COMPOSER_BODIES_PER_PR = 128
export const MAX_REVIEW_SUMMARY_BYTES = 65_536

export const REVIEW_DRAFT_COPY = {
  pending: 'Pending',
  open: 'Open',
  resolved: 'Resolved',
  reviewer: 'Reviewer',
  author: 'Author',
  reply: 'Reply',
  resolve: 'Resolve',
  reopen: 'Reopen',
  cancel: 'Cancel',
  addComment: 'Add comment',
  addCommentAt: (side: 'old' | 'new', line: number) => `Add comment on ${side} line ${line}`,
  addCommentInFile: (side: 'old' | 'new', line: number, path: string) => `Add comment on ${side} line ${line} in ${path}`,
  escapeKey: 'Esc',
  escapeHint: 'to discard',
  saveDraft: 'Save draft',
  saving: 'Saving…',
  saved: 'Draft saved',
  savedAt: (time: string) => `Saved ${time}`,
  sessionOnly: 'Session only',
  saveFailed: 'The draft could not be saved.',
  deleteFailed: 'The draft comment could not be removed.',
  write: 'Write',
  preview: 'Preview',
  bold: 'Bold',
  italic: 'Italic',
  code: 'Code',
  link: 'Link',
  placeholder: 'Leave a comment…',
  emptyPreview: 'Nothing to preview yet.',
  discardTitle: 'Discard this comment?',
  discardBody: 'You have unsaved edits. Discarding removes them.',
  discardConfirm: 'Discard',
  keepEditing: 'Keep editing',
  unavailable: 'Draft persistence is not available for this review tab yet because it is not linked '
    + 'to a local repository. Comments stay in this session only and are lost when the tab is closed.',
  pullRequestUnavailable: 'This pull request is not available in the local cache yet. '
    + 'Comments stay in this session only and are lost when the tab is closed.',
  sessionComments: 'Comments written before linking remain in this session only. Save their text in a new draft before closing this tab.',
  persisted: 'The review verdict, summary and inline comment drafts on this tab are saved automatically '
    + 'and restored after restarting GitVane. Nothing is sent to the provider until you submit.',
  finishReview: 'Finish review',
  finishReviewTitle: 'Finish your review',
  verdictLegend: 'Verdict',
  verdictApproved: 'Approve',
  verdictChangesRequested: 'Request changes',
  verdictCommented: 'Comment only',
  summaryLabel: 'Summary',
  summaryPlaceholder: 'Summarize your review (optional)…',
  summaryTooLong: `The review summary must be ${MAX_REVIEW_SUMMARY_BYTES.toLocaleString('en-US')} bytes or fewer.`,
  pendingCommentsHeading: 'Pending comments',
  pendingComments: (count: number) => `${pluralize(count, 'pending comment')} will be submitted with this review.`,
  noPendingComments: 'No pending comments. This will submit as a standalone review.',
  submit: 'Submit review',
  submitting: 'Submitting…',
  submitFailed: 'The review could not be submitted.',
  sessionSubmitUnavailable: 'Session-only inline comments cannot be submitted yet. Save their text '
    + 'elsewhere and remove them before submitting this review.',
  submitUncertain: 'The submission outcome is uncertain. Check the provider before retrying.',
  resolveUnsupported: 'Resolving threads from GitVane is not supported yet.',
  replyRequiresDiff: 'Open this comment from the Files tab to reply with location context.',
  editComment: 'Edit',
  removeDraftComment: 'Remove draft comment',
  discardReview: 'Discard draft review',
  discardReviewTitle: 'Discard this draft review?',
  discardReviewBody: 'This removes the verdict, summary and all pending comments on this review.',
  discardReviewConfirm: 'Discard review',
  anchorUnavailable: 'This comment could not be anchored to a line and was not saved.',
  anchorCheckFailed: 'The anchor check failed. Check your connection and try again.',
  reanchorFailed: 'Draft comments could not be checked against the new head.',
  orphanedAnchors: (count: number) => `${pluralize(count, 'draft comment')} could not be re-anchored. Review their locations before submitting.`,
  unconfirmedTitle: 'Submission not confirmed',
  interruptedTitle: 'Review submission needs recovery',
  interruptedBody: 'The submission stopped before GitVane could record its outcome. Check with the provider or discard this draft.',
  localAnalysisTitle: 'Comments are unavailable while a local analysis anchor is selected.',
  resolvingTitle: 'Preparing the review draft. Comments unlock when it is ready.',
  unconfirmedBody: 'The provider did not confirm this review was submitted. Confirm it went '
    + 'through, or reopen the draft to edit and retry.',
  confirmSubmitted: 'It went through',
  reopenSubmission: 'Reopen draft',
  reconcileSubmission: 'Check with provider',
  reconcilePartial: (posted: number, expected: number) => `The provider holds only ${posted} of ${expected} parts of this review. Resolve it there or discard the draft.`,
  reconcileStaged: 'GitLab still holds unpublished draft notes from this review. Delete them on GitLab without publishing them, then check again.',
  reconcileUndetermined:
    'The provider cannot confirm what it holds, for example because the submission predates start-time tracking, the review head moved after submitting, or the provider clock or approvals were unreadable. Check the change request, then confirm or discard the draft.',
  submitPartial: 'The provider accepted only part of this review. Check with the provider before retrying.',
  commentInsertMissing: 'The draft comment was not readable immediately after insertion.',
} as const

export interface MarkdownToolbarAction {
  id: 'bold' | 'italic' | 'code' | 'link'
  label: string
  prefix: string
  suffix: string
  placeholder: string
}

export const MARKDOWN_TOOLBAR_ACTIONS: readonly MarkdownToolbarAction[] = [
  { id: 'bold', label: REVIEW_DRAFT_COPY.bold, prefix: '**', suffix: '**', placeholder: 'bold text' },
  { id: 'italic', label: REVIEW_DRAFT_COPY.italic, prefix: '*', suffix: '*', placeholder: 'italic text' },
  { id: 'code', label: REVIEW_DRAFT_COPY.code, prefix: '`', suffix: '`', placeholder: 'code' },
  { id: 'link', label: REVIEW_DRAFT_COPY.link, prefix: '[', suffix: '](https://)', placeholder: 'link text' },
]

export interface ReviewThreadComment {
  id: string
  author: string
  body: string
  createdAtSeconds: number | null
  resolved: boolean
}

export interface PendingCommentSummary {
  id: string
  path: string
  line: number
  body: string
}

export type SelectableVerdict = Extract<ReviewDraftVerdictDto, 'approved' | 'changesRequested' | 'commented'>

export const REVIEW_DRAFT_VERDICT_OPTIONS: readonly { value: SelectableVerdict; label: string }[] = [
  { value: 'approved', label: REVIEW_DRAFT_COPY.verdictApproved },
  { value: 'changesRequested', label: REVIEW_DRAFT_COPY.verdictChangesRequested },
  { value: 'commented', label: REVIEW_DRAFT_COPY.verdictCommented },
]
