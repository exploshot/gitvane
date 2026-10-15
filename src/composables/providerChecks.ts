import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { PROVIDER_CHECK_STATE_ORDER, PROVIDER_COPY, PROVIDER_FAILURE_CHECK_OUTCOMES } from '@/constants/providers'
import type { ProviderCheck } from '@/types/generated/bindings'

export type CheckState = typeof PROVIDER_CHECK_STATE_ORDER[number]
export interface ReviewCheck { check: ProviderCheck; source: 'check' | 'status'; state: CheckState; jobId: string | null }
export interface ReviewCheckGroup { name: string; rows: ReviewCheck[]; counts: Record<CheckState, number> }

export function checkState(check: ProviderCheck): CheckState {
  const state = (check.conclusion ?? check.status).toLowerCase()
  if (PROVIDER_FAILURE_CHECK_OUTCOMES.has(state)) return 'failure'
  if (state === 'skipped' || state === 'neutral') return 'skipped'
  if (state === 'cancelled' || state === 'canceled') return 'cancelled'
  if (state === 'success') return 'success'
  return 'pending'
}

export function groupChecks(checks: readonly ProviderCheck[], statuses: readonly ProviderCheck[]): ReviewCheckGroup[] {
  const groups = new Map<string, ReviewCheckGroup>()
  for (const [items, canHaveLog] of [[checks, true], [statuses, false]] as const) {
    for (const check of items) {
      const name = canHaveLog ? check.workflow?.trim() || PROVIDER_COPY.otherChecks : PROVIDER_COPY.providerStatusChecks
      let group = groups.get(name)
      if (group === undefined) {
        group = { name, rows: [], counts: { failure: 0, pending: 0, success: 0, skipped: 0, cancelled: 0 } }
        groups.set(name, group)
      }
      const state = checkState(check)
      group.rows.push({ check, source: canHaveLog ? 'check' : 'status', state,
        jobId: canHaveLog && (check.status === 'running' || check.status === 'completed')
          && state !== 'skipped' ? check.jobId ?? null : null })
      group.counts[state] += 1
    }
  }
  const rank = (state: CheckState) => PROVIDER_CHECK_STATE_ORDER.indexOf(state)
  for (const group of groups.values()) group.rows.sort((left, right) => rank(left.state) - rank(right.state) || left.check.name.localeCompare(right.check.name))
  return [...groups.values()].sort((left, right) => rank(left.rows[0]!.state) - rank(right.rows[0]!.state) || left.name.localeCompare(right.name))
}

export function checkDuration(check: ProviderCheck): string | null {
  if (check.startedAt == null || check.completedAt == null) return null
  const seconds = Math.floor((Date.parse(check.completedAt) - Date.parse(check.startedAt)) / MILLISECONDS_PER_SECOND)
  return Number.isFinite(seconds) && seconds >= 0 ? PROVIDER_COPY.checkDuration(seconds) : null
}

export function checkFinished(check: ProviderCheck): string {
  if (check.completedAt == null) return ''
  const date = new Date(check.completedAt)
  return Number.isNaN(date.getTime()) ? '' : PROVIDER_COPY.checkFinished(date.toLocaleString())
}
