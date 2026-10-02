import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRebaseStore } from '@/stores/rebase'
import type { RebasePlan } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ buildRebasePlan: vi.fn(), listRebaseRecoveries: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const draft: RebasePlan = { upstreamOid: 'x'.repeat(40), headOid: 'h'.repeat(40), steps: [{ action: 'pick', commitOid: 'c'.repeat(40), message: null }] }
const rebuilt: RebasePlan = { upstreamOid: 'y'.repeat(40), headOid: 'h'.repeat(40), steps: [] }

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('interactive rebase plan requests', () => {
  it('prepares the fields when no draft exists and reports incomplete bases', () => {
    const rebase = useRebaseStore()
    expect(rebase.requestPlan('/a', { upstreamOid: 'y'.repeat(40), headOid: 'h'.repeat(40) }, true)).toBe('prepared')
    expect(rebase.sessionFor('/a').upstreamOid).toBe('y'.repeat(40))
    expect(rebase.requestPlan('/b', { upstreamOid: '', headOid: 'h'.repeat(40) }, false)).toBe('incomplete')
  })

  it('asks before replacing a draft onto a different base instead of ignoring the request', async () => {
    commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: rebuilt })
    const rebase = useRebaseStore()
    rebase.sessionFor('/a').plan = structuredClone(draft)
    expect(rebase.requestPlan('/a', { upstreamOid: rebuilt.upstreamOid, headOid: rebuilt.headOid }, true)).toBe('confirm')
    expect(rebase.sessionFor('/a').replacement).toEqual({ upstreamOid: rebuilt.upstreamOid, headOid: rebuilt.headOid })
    expect(rebase.sessionFor('/a').plan).toEqual(draft)
    await rebase.replaceDraft('/a')
    expect(commands.buildRebasePlan).toHaveBeenCalledWith('/a', rebuilt.upstreamOid, rebuilt.headOid)
    expect(rebase.sessionFor('/a').plan).toEqual(rebuilt)
    expect(rebase.sessionFor('/a').replacement).toBeNull()
  })

  it('refuses to replace while recoveries load, keeping the draft and letting the load finish', async () => {
    let finish!: (value: unknown) => void
    commands.listRebaseRecoveries.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const rebase = useRebaseStore()
    rebase.sessionFor('/a').plan = structuredClone(draft)
    expect(rebase.requestPlan('/a', { upstreamOid: rebuilt.upstreamOid, headOid: rebuilt.headOid }, true)).toBe('confirm')
    const loading = rebase.loadRecoveries('/a')
    expect(rebase.canReplaceDraft('/a')).toBe(false)
    await rebase.replaceDraft('/a')
    expect(commands.buildRebasePlan).not.toHaveBeenCalled()
    expect(rebase.sessionFor('/a').plan).toEqual(draft)
    expect(rebase.sessionFor('/a').replacement).not.toBeNull()
    finish({ status: 'ok', data: { entries: [] } })
    await loading
    expect(rebase.sessionFor('/a').recoveryState).toBe('ready')
    expect(rebase.canReplaceDraft('/a')).toBe(true)
  })

  it('keeps the draft and its base when rebuilding the replacement fails', async () => {
    commands.buildRebasePlan.mockResolvedValue({ status: 'error', error: { code: 'rebase', message: 'unreachable upstream' } })
    const rebase = useRebaseStore()
    const session = rebase.sessionFor('/a')
    session.plan = structuredClone(draft)
    session.upstreamOid = draft.upstreamOid
    session.headOid = draft.headOid
    expect(rebase.requestPlan('/a', { upstreamOid: rebuilt.upstreamOid, headOid: rebuilt.headOid }, true)).toBe('confirm')
    await rebase.replaceDraft('/a')
    expect(commands.buildRebasePlan).toHaveBeenCalledTimes(1)
    expect(session.plan).toEqual(draft)
    expect(session.upstreamOid).toBe(draft.upstreamOid)
    expect(session.error?.message).toBe('unreachable upstream')
  })

  it('keeps the draft when the user declines, the base matches, or no base was named', () => {
    const rebase = useRebaseStore()
    rebase.sessionFor('/a').plan = structuredClone(draft)
    expect(rebase.requestPlan('/a', { upstreamOid: 'y'.repeat(40), headOid: draft.headOid }, true)).toBe('confirm')
    rebase.keepDraft('/a')
    expect(rebase.sessionFor('/a').replacement).toBeNull()
    expect(rebase.sessionFor('/a').plan).toEqual(draft)
    expect(rebase.requestPlan('/a', { upstreamOid: draft.upstreamOid, headOid: draft.headOid }, true)).toBe('kept')
    expect(rebase.requestPlan('/a', { upstreamOid: 'y'.repeat(40), headOid: draft.headOid }, false)).toBe('kept')
    expect(commands.buildRebasePlan).not.toHaveBeenCalled()
  })

  it('scopes drafts per repository so another repository is neither reused nor discarded', () => {
    const rebase = useRebaseStore()
    rebase.sessionFor('/a').plan = structuredClone(draft)
    expect(rebase.requestPlan('/b', { upstreamOid: 'y'.repeat(40), headOid: 'h'.repeat(40) }, true)).toBe('prepared')
    rebase.discardPlan('/b')
    expect(rebase.sessionFor('/a').plan).toEqual(draft)
    expect(rebase.sessionFor('/b').plan).toBeNull()
  })

  it('reports a paused rebase as blocked', () => {
    const rebase = useRebaseStore()
    rebase.sessionFor('/a').execution = { sequencerHeadOid: 's'.repeat(40), appliedStepCount: 0, pause: { sequencerPath: '/seq', editCommitOid: 'e'.repeat(40), nextStepIndex: 0 } }
    expect(rebase.requestPlan('/a', { upstreamOid: 'y'.repeat(40), headOid: 'h'.repeat(40) }, true)).toBe('blocked')
  })
})
