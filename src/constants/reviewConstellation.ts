export const REVIEW_CONSTELLATION_DESIGN_COPY = {
  edgeLabel: (explanation: string, maximum: number): string => explanation.length > maximum ? `${explanation.slice(0, maximum)}…` : explanation,
  wholeReview: 'Whole pull request',
  sourceOrder: 'Source order',
  layout: 'Review layout',
  olderHead: (count: number): string => `${count} sections were reviewed at an older head. Recheck them against this head.`,
  showOlderSection: 'Show section to recheck',
} as const
