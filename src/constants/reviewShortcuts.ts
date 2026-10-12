export type ReviewShortcutId =
  | 'modeFiles'
  | 'modeComments'
  | 'modeConstellation'
  | 'nextNode'
  | 'previousNode'
  | 'nextSibling'
  | 'previousSibling'
  | 'nextFile'
  | 'previousFile'
  | 'nextStack'
  | 'previousStack'
  | 'toggleExpandNode'
  | 'closePaneOrComposer'
  | 'commentOnLine'
  | 'zoomIn'
  | 'zoomOut'
  | 'zoomToFit'
  | 'toggleDetailPane'
  | 'maximizeDetailPane'
  | 'openShortcutSheet'
  | 'nextHunk'
  | 'previousHunk'

export type ReviewShortcutGroup = 'navigation' | 'view' | 'diff'

export interface ReviewShortcut {
  readonly id: ReviewShortcutId
  readonly group: ReviewShortcutGroup
  readonly keys: readonly string[]
  readonly description: string
}

export const REVIEW_SHORTCUT_GROUP_COPY: Record<ReviewShortcutGroup, string> = {
  navigation: 'Moving through the review',
  view: 'Views and zoom',
  diff: 'Diff and comments',
}

export const REVIEW_SHORTCUT_KEY_LABELS: Readonly<Record<string, string>> = {
  ArrowUp: '↑',
  ArrowDown: '↓',
  ArrowLeft: '←',
  ArrowRight: '→',
  Enter: 'Enter',
  Escape: 'Esc',
}

export function reviewShortcutKeyLabel(key: string): string {
  return REVIEW_SHORTCUT_KEY_LABELS[key] ?? key
}

export const REVIEW_SHORTCUTS: readonly ReviewShortcut[] = [
  { id: 'modeFiles', group: 'view', keys: ['1'], description: 'Skim density in Constellation; otherwise switch to Files' },
  { id: 'modeComments', group: 'view', keys: ['2'], description: 'Standard density in Constellation; otherwise switch to Comments' },
  { id: 'modeConstellation', group: 'view', keys: ['3'], description: 'Everything density in Constellation; otherwise switch to Constellation' },
  { id: 'nextNode', group: 'navigation', keys: ['j', 'J', 'n', 'N', 'ArrowDown'], description: 'Select the next node' },
  { id: 'previousNode', group: 'navigation', keys: ['k', 'K', 'ArrowUp'], description: 'Select the previous node' },
  { id: 'nextSibling', group: 'navigation', keys: ['l', 'ArrowRight'], description: 'Select the next sibling in the tree' },
  { id: 'previousSibling', group: 'navigation', keys: ['h', 'ArrowLeft'], description: 'Select the previous sibling in the tree' },
  { id: 'nextFile', group: 'navigation', keys: [']'], description: 'Select the next file' },
  { id: 'previousFile', group: 'navigation', keys: ['['], description: 'Select the previous file' },
  { id: 'nextStack', group: 'navigation', keys: ['}'], description: 'Select the next stack' },
  { id: 'previousStack', group: 'navigation', keys: ['{'], description: 'Select the previous stack' },
  { id: 'toggleExpandNode', group: 'diff', keys: ['Enter', 'o'], description: 'Expand or collapse the focused node' },
  { id: 'closePaneOrComposer', group: 'diff', keys: ['Escape'], description: 'Close the open composer, else the detail pane' },
  { id: 'commentOnLine', group: 'diff', keys: ['c'], description: 'Comment on the focused diff line' },
  { id: 'zoomIn', group: 'view', keys: ['+'], description: 'Zoom in' },
  { id: 'zoomOut', group: 'view', keys: ['-'], description: 'Zoom out' },
  { id: 'zoomToFit', group: 'view', keys: ['0', 'f'], description: 'Fit the whole layout to view' },
  { id: 'toggleDetailPane', group: 'diff', keys: ['\\'], description: 'Collapse or expand the detail pane' },
  { id: 'maximizeDetailPane', group: 'diff', keys: ['m', 'M'], description: 'Mark read in Constellation; otherwise maximize or restore the detail pane' },
  { id: 'openShortcutSheet', group: 'view', keys: ['?'], description: 'Show keyboard shortcuts' },
  { id: 'nextHunk', group: 'navigation', keys: [], description: 'Step to the next hunk inside an expanded node before crossing to the next node' },
  { id: 'previousHunk', group: 'navigation', keys: [], description: 'Step to the previous hunk inside an expanded node before crossing to the previous node' },
]

export const REVIEW_SHORTCUT_GROUP_ORDER: readonly ReviewShortcutGroup[] = ['navigation', 'diff', 'view']

export const REVIEW_SHORTCUT_KEYS: Record<ReviewShortcutId, readonly string[]> = Object.fromEntries(
  REVIEW_SHORTCUTS.map((shortcut) => [shortcut.id, shortcut.keys]),
) as Record<ReviewShortcutId, readonly string[]>
