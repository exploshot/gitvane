import { describe, expect, it, vi } from 'vitest'

import { reorderedHistoryPlan } from '@/composables/historyReorder'
import { prepareHistoryReorder } from '@/composables/useHistoryReorderPlan'
import { HISTORY_REORDER_COPY } from '@/constants/historyReorder'
import type { BranchRef, RebasePlan } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ buildRebasePlan: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const base = 'base'
const plan: RebasePlan = {
  upstreamOid: base, headOid: 'head', steps: [
    { action: 'pick', commitOid: 'oldest', message: null },
    { action: 'pick', commitOid: 'middle', message: null },
    { action: 'pick', commitOid: 'head', message: null },
  ],
}
const branch: BranchRef = {
  name: 'feature', fullName: 'refs/heads/feature', kind: 'localBranch', remoteName: null, targetSha: 'head', isHead: true,
  upstream: 'origin/main', ahead: plan.steps.length, behind: 0,
}
const upstream: BranchRef = {
  name: 'origin/main', fullName: 'refs/remotes/origin/main', kind: 'remoteBranch', remoteName: 'origin', targetSha: base,
  isHead: false, upstream: null, ahead: 0, behind: 0,
}

describe('history reorder', () => {
  it('moves a step in replay order according to the visual drop half', () => {
    expect(plan.steps.length).toBeGreaterThan(0)
    const newer = reorderedHistoryPlan(plan, { sourceSha: 'oldest', targetSha: 'head', before: true })
    expect(newer?.steps.map(step => step.commitOid)).toEqual(['middle', 'head', 'oldest'])
    const older = reorderedHistoryPlan(plan, { sourceSha: 'head', targetSha: 'oldest', before: false })
    expect(older?.steps.map(step => step.commitOid)).toEqual(['head', 'oldest', 'middle'])
    expect(plan.steps.map(step => step.commitOid)).toEqual(['oldest', 'middle', 'head'])
    expect(reorderedHistoryPlan(plan, { sourceSha: 'head', targetSha: 'middle', before: true })).toBeNull()
  })

  it('admits commits strictly above the tracked upstream', async () => {
    commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: plan })
    const result = await prepareHistoryReorder('/repo', branch, [upstream])
    expect(result.reason).toBeNull()
    expect(result.ready?.shas.size).toBe(plan.steps.length)
    expect(result.ready?.shas.has('head')).toBe(true)
    expect(result.ready?.shas.has(base)).toBe(false)
    expect(commands.buildRebasePlan).toHaveBeenCalledWith('/repo', base, 'head')
  })

  it('refuses a replay range that another remote already contains', async () => {
    commands.buildRebasePlan.mockReset()
    const other = { ...upstream, name: 'backup/feature', fullName: 'refs/remotes/backup/feature', targetSha: 'published-tip' }
    commands.buildRebasePlan.mockResolvedValueOnce({ status: 'ok', data: plan })
    commands.buildRebasePlan.mockResolvedValueOnce({ status: 'ok', data: {
      upstreamOid: base, headOid: other.targetSha, steps: [{ action: 'pick', commitOid: 'middle', message: null }],
    } })
    const result = await prepareHistoryReorder('/repo', branch, [upstream, other])
    expect([upstream, other].length).toBeGreaterThan(0)
    expect(result).toEqual({ ready: null, reason: HISTORY_REORDER_COPY.published })
  })

  it('refuses a branch without a confirmed upstream boundary', async () => {
    commands.buildRebasePlan.mockClear()
    const result = await prepareHistoryReorder('/repo', { ...branch, upstream: null }, [upstream])
    expect(result.reason).toBe(HISTORY_REORDER_COPY.noUpstream)
    expect(commands.buildRebasePlan).not.toHaveBeenCalled()
  })
})
