import { DASHBOARD_SUMMARY_COPY as copy } from '@/constants/dashboardSummary'

export interface SummaryChip {
  value: string
  detail: string
}

export interface PullRequestChipInput {
  loaded: number
  available: number
  truncated: boolean
  incomplete: boolean
}

export function pullRequestChip({ loaded, available, truncated, incomplete }: PullRequestChipInput): SummaryChip {
  const hiddenByLimit = available > loaded
  const limited = hiddenByLimit || truncated || incomplete
  const value = loaded === 0 && limited ? copy.unknown : hiddenByLimit || truncated ? copy.atLeast(loaded) : String(loaded)
  const detail = incomplete ? copy.partialCache : hiddenByLimit ? copy.loadedOfAvailable(loaded, available) : truncated ? copy.newestOnly : copy.cached
  return { value, detail }
}

export function attentionChip(input: { hasStatus: boolean; valid: boolean; refreshing: boolean; attentionCount: number; total: number; unavailable: number }): SummaryChip {
  const value = !input.hasStatus || (input.attentionCount === 0 && !input.valid) ? copy.unknown : String(input.attentionCount)
  const detail = input.refreshing ? copy.unknown : input.valid ? copy.currentStatus(input.total)
    : copy.partialStatus(input.total - input.unavailable, input.unavailable)
  return { value, detail }
}
