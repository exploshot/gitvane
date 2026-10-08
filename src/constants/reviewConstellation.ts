import { pluralize } from '@/utils/pluralize'

export const REVIEW_CONSTELLATION_DESIGN_COPY = {
  edgeLabel: (explanation: string, maximum: number): string => explanation.length > maximum ? `${explanation.slice(0, maximum)}…` : explanation,
  wholeReview: 'Whole pull request',
  sourceOrder: 'Source order',
  layout: 'Review layout',
  olderHead: (count: number): string => `${pluralize(count, 'section needs', 'sections need')} re-check. Reviewed at an older head; changes since that read are unknown.`,
  changedHead: (count: number): string => `${pluralize(count, 'section has', 'sections have')} changed since your review.`,
  showChangedSection: 'Show changed section',
  showOlderSection: 'Show section to recheck',
} as const
