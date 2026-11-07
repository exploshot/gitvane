import type { StatusTone } from '@/constants/shell'
import type {
  MultiplanBucket, MultiplanCiStatus, MultiplanDecision, MultiplanPr, MultiplanPrStatus,
  MultiplanQuestion, MultiplanSnapshot, MultiplanVerifyOutcome,
} from '@/types/generated/bindings'

export const MULTIPLAN_PRESENTATION_COPY = {
  board: 'Look at next',
  next: 'Do next',
  dependencies: 'Dependencies',
  search: 'Key, title, repository or group',
  empty: 'No active PRs',
  noMatches: 'No matching PRs',
  noRanked: 'No next PRs',
  answer: 'Answer',
  approve: 'Approve',
  view: 'View',
  close: 'Close',
  previous: 'Previous',
  nextPr: 'Next',
  markRead: 'Mark read',
  subPlan: 'Sub-plan',
  verify: 'Verify checks',
  questions: 'Questions',
  noSteps: 'No steps',
  noChecks: 'No checks',
  noQuestions: 'No questions',
  askQuestion: 'Add question',
  questionPrompt: 'Question',
  questionOption: (position: number) => `Option ${position}`,
  addQuestionOption: 'Add option',
  removeQuestionOption: (position: number) => `Remove option ${position}`,
  questionRecommendation: 'Recommended option',
  noRecommendation: 'No recommendation',
  recommendationNote: 'Recommendation note',
  acceptSuggestion: 'Accept suggestion',
  dismissSuggestion: 'Dismiss suggestion',
  required: 'Required',
  recommended: 'Recommended',
  note: 'Decision note',
  confirmApproval: 'Confirm approval',
  cancel: 'Cancel',
  contentHash: 'Content hash',
  decisions: 'Decisions',
  noDecisions: 'No decisions',
  minutesUnknown: 'Minutes unknown',
  done: 'Done',
  planned: 'Planned',
  missingPr: 'Multiplan PR unavailable',
  missingGroup: 'Multiplan group unavailable',
  missingOption: 'Multiplan answer unavailable',
  matches: (matching: number, total: number) => `${matching} / ${total} PRs`,
  questionCount: (count: number) => `${count} open questions`,
  minutes: (minutes: number) => `${minutes} min`,
  unblocks: (count: number) => `Unblocks ${count}`,
  eligible: (count: number) => `${count} eligible`,
  context: (cost: number) => `Context ${cost}`,
  extraKeys: (count: number) => `+${count}`,
  builds: (start: string) => `Builds tonight ${start}`,
} as const

export const MULTIPLAN_BUCKET_LABELS: Record<MultiplanBucket, string> = {
  needsAnswer: 'Answer a question',
  needsApproval: 'Approve to build',
  readyToBuild: 'Ready to build',
  waiting: 'Waits on open PRs',
  inProgress: 'Running now',
}

export const MULTIPLAN_BUCKET_ACTIONS: Record<MultiplanBucket, string> = {
  needsAnswer: MULTIPLAN_PRESENTATION_COPY.answer,
  needsApproval: MULTIPLAN_PRESENTATION_COPY.approve,
  readyToBuild: MULTIPLAN_PRESENTATION_COPY.view,
  waiting: MULTIPLAN_PRESENTATION_COPY.view,
  inProgress: MULTIPLAN_PRESENTATION_COPY.view,
}

export const MULTIPLAN_STATUS_PRESENTATION: Record<MultiplanPrStatus, { label: string; tone: StatusTone }> = {
  'not-started': { label: 'Not started', tone: 'neutral' },
  'waits-you': { label: 'Needs your answer', tone: 'warning' },
  'needs-fix': { label: 'Needs fix', tone: 'danger' },
  'ready-merge': { label: 'Ready to merge', tone: 'success' },
  'in-progress': { label: 'In progress', tone: 'accent' },
  merged: { label: 'Merged', tone: 'success' },
}

export const MULTIPLAN_CI_PRESENTATION: Record<MultiplanCiStatus, { label: string; tone: StatusTone }> = {
  green: { label: 'CI green', tone: 'success' },
  red: { label: 'CI red', tone: 'danger' },
  running: { label: 'CI running', tone: 'accent' },
  flaky: { label: 'CI flaky', tone: 'warning' },
  unknown: { label: 'CI unknown', tone: 'neutral' },
}

export const MULTIPLAN_VERIFY_PRESENTATION: Record<MultiplanVerifyOutcome, { label: string; tone: StatusTone }> = {
  planned: { label: 'Planned', tone: 'neutral' },
  running: { label: 'Running', tone: 'accent' },
  passed: { label: 'Passed', tone: 'success' },
  failed: { label: 'Failed', tone: 'danger' },
}

export const MULTIPLAN_QUESTION_STATE_LABELS = {
  open: 'Open', suggested: 'Suggested', answered: 'Answered', withdrawn: 'Withdrawn',
} as const

export const MULTIPLAN_READ_PRESENTATION = {
  unread: { label: 'Unread', tone: 'neutral' },
  read: { label: 'Read', tone: 'success' },
  changed: { label: 'Changed', tone: 'warning' },
} as const satisfies Record<string, { label: string; tone: StatusTone }>

export type MultiplanReadState = keyof typeof MULTIPLAN_READ_PRESENTATION

export const MULTIPLAN_PANEL_WIDTH_PX = 520
export const MULTIPLAN_RANK_FIRST = 1
export const MULTIPLAN_LOCAL_READER = 'local-user'
export const MULTIPLAN_EDITABLE_SELECTOR = 'input,textarea,select,[contenteditable="true"],[role="radiogroup"]'

export function multiplanReadState(snapshot: MultiplanSnapshot, pr: MultiplanPr): MultiplanReadState {
  const mark = snapshot.readMarks.find(item => item.prId === pr.id && item.readBy === MULTIPLAN_LOCAL_READER)
  if (mark === undefined) return 'unread'
  return mark.readContentHash === pr.contentHash ? 'read' : 'changed'
}

export function multiplanOpenQuestionCount(snapshot: MultiplanSnapshot, prId: string): number {
  return snapshot.questions.filter(question => question.prId === prId && question.state === 'open').length
}

export function multiplanCurrentDecision(snapshot: MultiplanSnapshot, question: MultiplanQuestion): MultiplanDecision | null {
  if (question.state !== 'answered') return null
  const decision = snapshot.decisions.find(item => item.questionId === question.id
    && item.questionContentHash === question.contentHash
    && question.options.some(option => option.id === item.optionId))
  return decision === undefined ? null : decision
}

export function multiplanPr(snapshot: MultiplanSnapshot, id: string): MultiplanPr {
  const pr = snapshot.prs.find(item => item.id === id)
  if (pr === undefined) throw new Error(MULTIPLAN_PRESENTATION_COPY.missingPr)
  return pr
}

export function multiplanGroupLabel(snapshot: MultiplanSnapshot, id: string): string {
  const group = snapshot.groups.find(item => item.id === id)
  if (group === undefined) throw new Error(MULTIPLAN_PRESENTATION_COPY.missingGroup)
  return group.label
}
