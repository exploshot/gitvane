export const REVIEW_CONSTELLATION_DESIGN_COPY = {
  edgeLabel: (explanation: string, maximum: number): string => explanation.length > maximum ? `${explanation.slice(0, maximum)}…` : explanation,
  wholeReview: 'Whole pull request',
  sourceOrder: 'Source order',
  layout: 'Review layout',
  olderHead: (count: number): string => `${count} ${count === 1 ? 'section needs' : 'sections need'} re-check. Reviewed at an older head; changes since that read are unknown.`,
  showOlderSection: 'Show section to recheck',
} as const
