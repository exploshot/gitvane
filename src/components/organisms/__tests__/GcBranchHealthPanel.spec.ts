import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcBranchHealthPanel from '@/components/organisms/GcBranchHealthPanel.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { BRANCH_HEALTH_BUSY_BLOCKERS, BRANCH_HEALTH_COPY, BRANCH_HEALTH_OCCUPIED_CODE, DEFAULT_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { BranchHygieneVerdict } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ classifyBranchHygiene: vi.fn(), removeBranchAndWorktree: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const tip = 'a'.repeat(40)
const recentTip = 'd'.repeat(40)
const baseTip = 'b'.repeat(40)
const verdict = { kind: 'landed', evidence: { equivalence: 'reachable', baseTipOid: baseTip, matched: [] } } satisfies BranchHygieneVerdict

function report() {
  return {
    baseRef: 'refs/heads/main', baseRefName: 'refs/heads/main', baseTipOid: baseTip,
    entries: [
      { branchName: 'old', tipOid: tip, isHead: false, verdict, worktree: null, worktrees: [], worktreePaths: [] },
      { branchName: 'recent', tipOid: recentTip, isHead: false, verdict, worktree: null, worktrees: [], worktreePaths: [] },
      { branchName: 'linked', tipOid: 'c'.repeat(40), isHead: false, verdict,
        worktree: { path: '/linked' }, worktreePaths: ['/linked'],
        worktrees: [{ path: '/linked', isCurrent: false, locked: false, cleanliness: 'clean' }] },
    ],
    health: { staleAfterDays: DEFAULT_STALE_AFTER_DAYS, rows: [
      { branchName: 'old', tipOid: tip, ageDays: 60, ahead: 2, behind: 3, stale: true, merged: true,
        debt: 65, reason: 'merged', protected: false },
      { branchName: 'linked', tipOid: 'c'.repeat(40), ageDays: 3, ahead: 0, behind: 0, stale: false, merged: true,
        debt: 3, reason: 'merged', protected: true },
      { branchName: 'recent', tipOid: recentTip, ageDays: 2, ahead: 0, behind: 0, stale: false, merged: true,
        debt: 2, reason: 'merged', protected: false },
      { branchName: 'main', tipOid: baseTip, ageDays: 1, ahead: 0, behind: 0, stale: false, merged: false,
        debt: 1, reason: 'current', protected: true },
    ] },
  }
}

function mountPanel(repoPath: string | null = '/repo') {
  const repository = useRepositoryStore()
  repository.branches = [
    { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null,
      targetSha: baseTip, isHead: true, upstream: null, ahead: 0, behind: 0 },
    { name: 'other', fullName: 'refs/heads/other', kind: 'localBranch', remoteName: null,
      targetSha: tip, isHead: false, upstream: null, ahead: 0, behind: 0 },
  ]
  return mount(GcBranchHealthPanel, { props: { repoPath, active: true }, attachTo: document.body })
}

async function confirmDelete(): Promise<void> {
  const button = document.querySelector<HTMLButtonElement>('[data-ui="branch-health.confirm-delete"]')
  expect(button).not.toBeNull()
  button?.click()
  await flushPromises()
}

enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
  commands.classifyBranchHygiene.mockReset().mockResolvedValue({ status: 'ok', data: report() })
  commands.removeBranchAndWorktree.mockReset().mockResolvedValue({ status: 'ok', data: { branchName: 'old' } })
})

it('lists ranked health and opens a branch in the graph while protecting worktrees', async () => {
  const wrapper = mountPanel()
  await flushPromises()
  expect(commands.classifyBranchHygiene).toHaveBeenCalledWith('/repo', 'refs/heads/main', DEFAULT_STALE_AFTER_DAYS)
  expect(wrapper.get('[data-ui="branch-health.status.old"]').text()).toBe(BRANCH_HEALTH_COPY.reason.stale)
  expect(wrapper.get('[data-ui="branch-health.status.linked"]').text()).toBe(BRANCH_HEALTH_COPY.worktreeProtected)
  expect(wrapper.get('[data-ui="branch-health.status.main"]').text()).toBe(BRANCH_HEALTH_COPY.protected)
  expect(wrapper.get('[data-ui="branch-health.status.old"]').classes()).toContain('bg-failed')
  expect(wrapper.get('[data-ui="branch-health.queue"]').find('[role="table"]').exists()).toBe(true)
  expect(wrapper.get('[data-ui="branch-health.eligible-count"]').text()).toBe(BRANCH_HEALTH_COPY.eligibleCount(2))
  expect(wrapper.get('[data-ui="branch-health.queue"]').getComponent(GcSectionHeader).props('variant')).toBe('eyebrow')
  expect(wrapper.get('[data-ui="branch-health.delete-selected"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="branch-health.delete-selected"]').text()).toBe(BRANCH_HEALTH_COPY.deleteSelected(0))
  expect(useMessagesStore().items).toHaveLength(0)
  expect(wrapper.findAll('button[aria-label^="Open "]').map(button => button.text())).toEqual(['old', 'linked', 'recent', 'main'])
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('linked')}"]`).attributes('disabled')).toBeDefined()
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('linked')}"]`).attributes('title')).toBe(BRANCH_HEALTH_COPY.worktreeProtected)
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('main')}"]`).attributes('disabled')).toBeDefined()
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('main')}"]`).attributes('title')).toBe(BRANCH_HEALTH_COPY.protected)
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.openGraph('old')}"]`).find('svg').exists()).toBe(true)
  expect(wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.openGraph('old')}"]`).classes()).not.toContain('underline')
  const zeroCells = wrapper.get('[data-ui="branch-health.status.linked"]').element.parentElement?.querySelectorAll('[role="cell"]')
  expect(zeroCells?.length).toBe(7)
  for (const cell of Array.from(zeroCells ?? []).slice(3)) {
    expect(cell.classList.contains('text-right')).toBe(true)
    expect(cell.classList.contains('tabular-nums')).toBe(true)
  }
  expect(zeroCells?.[4]?.classList.contains('text-tx3')).toBe(true)
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.openGraph('old')}"]`).trigger('click')
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.openGraph('main')}"]`).trigger('click')
  expect(wrapper.emitted('openGraph')).toEqual([[tip], [baseTip]])
})

it('tracks branch classification in background jobs while the request is pending', async () => {
  let finish: ((value: unknown) => void) | undefined
  commands.classifyBranchHygiene.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const wrapper = mountPanel()
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks).toHaveLength(1)
  expect(tasks.tasks[0]).toMatchObject({ kind: 'component-progress', repoPath: '/repo',
    subject: BRANCH_HEALTH_COPY.heading, identityKey: JSON.stringify(['refs/heads/main', DEFAULT_STALE_AFTER_DAYS]) })
  expect(wrapper.find('.branch-health-skeleton').exists()).toBe(false)
  expect(wrapper.find('[data-ui="branch-health.queue"]').exists()).toBe(false)
  finish?.({ status: 'ok', data: report() })
  await flushPromises()
  expect(tasks.tasks).toHaveLength(0)
  expect(wrapper.findAll('.branch-health-row[role="row"]')).toHaveLength(report().health.rows.length + 1)
})

it('abandons stale classification and keeps its successor active', async () => {
  const finishes: Array<(value: unknown) => void> = []
  commands.classifyBranchHygiene.mockImplementation(() => new Promise(resolve => { finishes.push(resolve) }))
  const wrapper = mountPanel()
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks).toHaveLength(1)
  const firstId = tasks.tasks[0]?.id
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).setValue('7')
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).trigger('blur')
  expect(commands.classifyBranchHygiene).toHaveBeenCalledTimes(2)
  expect(tasks.tasks).toHaveLength(1)
  expect(tasks.tasks[0]?.id).not.toBe(firstId)
  expect(tasks.tasks[0]?.identityKey).toBe(JSON.stringify(['refs/heads/main', 7]))
  finishes[0]?.({ status: 'ok', data: report() })
  await flushPromises()
  expect(tasks.tasks).toHaveLength(1)
  expect(wrapper.find('[data-ui="branch-health.queue"]').exists()).toBe(false)
  finishes[1]?.({ status: 'ok', data: report() })
  await flushPromises()
  expect(tasks.tasks).toHaveLength(0)
  expect(wrapper.find('[data-ui="branch-health.queue"]').exists()).toBe(true)
})

it('abandons a running classification when the panel unmounts', () => {
  commands.classifyBranchHygiene.mockImplementation(() => new Promise(() => {}))
  const wrapper = mountPanel()
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks).toHaveLength(1)
  wrapper.unmount()
  expect(tasks.tasks).toHaveLength(0)
})

it('reloads against a selected base and configurable stale threshold', async () => {
  const wrapper = mountPanel()
  await flushPromises()
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.base}"]`).setValue('refs/heads/other')
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).setValue('7')
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).trigger('blur')
  await flushPromises()
  expect(commands.classifyBranchHygiene).toHaveBeenLastCalledWith('/repo', 'refs/heads/other', 7)
  const refresh = wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.refresh}"]`)
  expect(refresh.attributes('title')).toBeUndefined()
  expect(wrapper.findAllComponents(GcTooltip).find(tooltip => tooltip.find('[data-ui="branch-health.refresh"]').exists())?.props('text')).toBe(BRANCH_HEALTH_COPY.refresh)
  await wrapper.get('[data-ui="branch-health.refresh"]').trigger('click')
  await flushPromises()
  expect(commands.classifyBranchHygiene).toHaveBeenCalledTimes(4)
})

it('sends invalid stale thresholds to the message centre without inline errors', async () => {
  const wrapper = mountPanel()
  await flushPromises()
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).setValue('invalid')
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).trigger('blur')
  const messages = useMessagesStore().items
  expect(messages.length).toBeGreaterThan(0)
  expect(messages.filter(item => item.text === BRANCH_HEALTH_COPY.invalidDays)).toHaveLength(1)
  expect(wrapper.text()).not.toContain(BRANCH_HEALTH_COPY.invalidDays)
  expect(commands.classifyBranchHygiene).toHaveBeenCalledTimes(1)
  expect((wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.staleAfter}"]`).element as HTMLInputElement).value).toBe(String(DEFAULT_STALE_AFTER_DAYS))
})

it('shows an empty state above protected rows when no branch can be cleaned up', async () => {
  const data = report()
  data.health.rows = data.health.rows.map(row => ({ ...row, protected: true }))
  commands.classifyBranchHygiene.mockResolvedValue({ status: 'ok', data })
  const wrapper = mountPanel()
  await flushPromises()
  const card = wrapper.get('[data-ui="branch-health.queue"]')
  expect(card.get('[data-ui="branch-health.eligible-count"]').text()).toBe(BRANCH_HEALTH_COPY.eligibleCount(0))
  expect(card.get('[data-ui="empty-state"]').text()).toContain(BRANCH_HEALTH_COPY.nothingToClean)
  expect(card.get('[data-ui="empty-state"]').classes()).toContain('gc-empty-state--stage')
  expect(card.get('[data-ui="empty-state"]').element.compareDocumentPosition(card.get('[role="table"]').element)
    & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  expect(card.findAll('.branch-health-row[role="row"]')).toHaveLength(data.health.rows.length + 1)
  expect(card.get(`[aria-label="${BRANCH_HEALTH_COPY.select('old')}"]`).attributes('disabled')).toBeDefined()
  expect(card.get(`[aria-label="${BRANCH_HEALTH_COPY.select('old')}"]`).attributes('title')).toBe(BRANCH_HEALTH_COPY.protected)
  expect(card.get('[data-ui="branch-health.delete-selected"]').attributes('disabled')).toBeDefined()
  expect(card.get('[data-ui="branch-health.delete-selected"]').classes()).toContain('border-bd')
})

it('requires confirmation before bulk deletion through the hygiene mutation', async () => {
  const wrapper = mountPanel()
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
  await flushPromises()
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('old')}"]`).setValue(true)
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('recent')}"]`).setValue(true)
  expect(wrapper.get('[data-ui="branch-health.delete-selected"]').text()).toBe(BRANCH_HEALTH_COPY.deleteSelected(2))
  expect(commands.removeBranchAndWorktree).not.toHaveBeenCalled()
  await wrapper.get('[data-ui="branch-health.delete-selected"]').trigger('click')
  expect(commands.removeBranchAndWorktree).not.toHaveBeenCalled()
  await confirmDelete()
  expect(commands.removeBranchAndWorktree).toHaveBeenCalledWith('/repo', 'refs/heads/main', {
    branchName: 'old', observedTipOid: tip, observedVerdict: verdict,
  })
  expect(commands.removeBranchAndWorktree).toHaveBeenCalledWith('/repo', 'refs/heads/main', {
    branchName: 'recent', observedTipOid: recentTip, observedVerdict: verdict,
  })
  expect(commands.removeBranchAndWorktree).toHaveBeenCalledTimes(2)
})

const OCCUPIED_MESSAGE = 'worktree /linked is occupied by an agent'
const LEASE_BUSY_MESSAGE = 'repository lease is busy; holder: unknown'

const skippedCases = [
  { name: 'repository lease busy', error: { code: 'busy', message: LEASE_BUSY_MESSAGE,
    refusal: { kind: 'busy', reason: 'repositoryLease' } },
  blocker: BRANCH_HEALTH_BUSY_BLOCKERS.get('busy') },
  { name: 'worktree locked by an agent', error: { code: 'worktree_locked_by_agent', message: 'locked' },
    blocker: BRANCH_HEALTH_BUSY_BLOCKERS.get('worktree_locked_by_agent') },
  { name: 'worktree occupied by an agent', error: { code: BRANCH_HEALTH_OCCUPIED_CODE, message: OCCUPIED_MESSAGE },
    blocker: OCCUPIED_MESSAGE },
] as const

const failedCases = [
  { name: 'owned remote data busy', error: { code: 'busy', message: 'owned remote data is busy',
    refusal: { kind: 'busy', reason: 'ownedRemoteData' } } },
  { name: 'history index retry', error: { code: 'busy', message: 'history index workers are busy' } },
  { name: 'unrelated error', error: { code: 'validation', message: 'invalid branch' } },
] as const

async function removeSelectedWith(error: unknown): Promise<string[]> {
  commands.removeBranchAndWorktree.mockImplementation(async (_path: string, _base: string, request: { branchName: string }) => (
    request.branchName === 'old'
      ? { status: 'error', error }
      : { status: 'ok', data: { branchName: request.branchName } }))
  const wrapper = mountPanel()
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
  await flushPromises()
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('old')}"]`).setValue(true)
  await wrapper.get(`[aria-label="${BRANCH_HEALTH_COPY.select('recent')}"]`).setValue(true)
  expect(wrapper.get('[data-ui="branch-health.delete-selected"]').text()).toBe(BRANCH_HEALTH_COPY.deleteSelected(2))
  await wrapper.get('[data-ui="branch-health.delete-selected"]').trigger('click')
  await confirmDelete()
  expect(wrapper.text()).not.toContain(BRANCH_HEALTH_COPY.skippedBusy('old', ''))
  return commands.removeBranchAndWorktree.mock.calls.map(call => call[2].branchName)
}

it.each(skippedCases)('skips a candidate refused as $name naming its blocker and removes the idle one', async ({ error, blocker }) => {
  expect(blocker).toBeDefined()
  expect(skippedCases.length).toBe(new Set(skippedCases.map(item => item.name)).size)
  const attempted = await removeSelectedWith(error)
  expect(attempted).toEqual(['old', 'recent'])
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'warning', text: BRANCH_HEALTH_COPY.skippedBusy('old', blocker ?? '') })
  expect(messages.some(item => item.severity === 'error')).toBe(false)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
})

it.each(failedCases)('records a candidate refused as $name as a failure and stops', async ({ error }) => {
  expect(failedCases.length).toBe(new Set(failedCases.map(item => item.name)).size)
  const attempted = await removeSelectedWith(error)
  expect(attempted).toEqual(['old'])
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  expect(useMessagesStore().items.some(item => item.severity === 'warning')).toBe(false)
})

it('allows selecting a gone branch whose content landed without unique commits', async () => {
  const data = report()
  const goneTip = 'e'.repeat(40)
  const goneVerdict = {
    kind: 'gone', upstreamRef: 'refs/remotes/origin/gone',
    content: verdict, uniqueContent: null,
  } satisfies BranchHygieneVerdict
  const goneEntry = { branchName: 'gone', tipOid: goneTip, isHead: false, verdict: goneVerdict,
    worktree: null, worktrees: [], worktreePaths: [] }
  const uniqueTip = 'f'.repeat(40)
  const uniqueEntry = { branchName: 'gone-unique', tipOid: uniqueTip, isHead: false,
    verdict: { ...goneVerdict, uniqueContent: { unreachableCommitOid: uniqueTip } },
    worktree: null, worktrees: [], worktreePaths: [] }
  data.health.rows.push({ branchName: 'gone', tipOid: goneTip, ageDays: 4, ahead: 0, behind: 0,
    stale: false, merged: true, debt: 4, reason: 'merged', protected: false })
  data.health.rows.push({ branchName: 'gone-unique', tipOid: uniqueTip, ageDays: 4, ahead: 1, behind: 0,
    stale: false, merged: false, debt: 5, reason: 'current', protected: false })
  commands.classifyBranchHygiene.mockResolvedValue({ status: 'ok', data: {
    ...data, entries: [...data.entries, goneEntry, uniqueEntry],
  } })
  const wrapper = mountPanel()
  await flushPromises()
  const selectors = wrapper.findAll('input[type="checkbox"]')
  expect(selectors.length).toBeGreaterThan(0)
  const selector = wrapper.find(`[aria-label="${BRANCH_HEALTH_COPY.select('gone')}"]`)
  expect(selector.exists()).toBe(true)
  expect(selector.attributes('disabled')).toBeUndefined()
  const uniqueSelector = wrapper.find(`[aria-label="${BRANCH_HEALTH_COPY.select('gone-unique')}"]`)
  expect(uniqueSelector.exists()).toBe(true)
  expect(uniqueSelector.attributes('disabled')).toBeDefined()
  await selector.setValue(true)
  await wrapper.get('[data-ui="branch-health.delete-selected"]').trigger('click')
  await confirmDelete()
  expect(commands.removeBranchAndWorktree).toHaveBeenCalledWith('/repo', 'refs/heads/main', {
    branchName: 'gone', observedTipOid: goneTip, observedVerdict: goneVerdict,
  })
})

it('renders an unavailable state for missing and failed repositories', async () => {
  const missing = mountPanel(null)
  await flushPromises()
  expect(commands.classifyBranchHygiene).not.toHaveBeenCalled()
  expect(missing.text()).not.toContain(BRANCH_HEALTH_COPY.unavailable)
  missing.unmount()
  commands.classifyBranchHygiene.mockResolvedValue({ status: 'error', error: { code: 'repository_not_in_session', message: 'Session unavailable' } })
  const failed = mountPanel()
  await flushPromises()
  expect(failed.text()).not.toContain('Session unavailable')
  const messages = useMessagesStore().items
  const tasks = useBackgroundTasksStore()
  expect(messages.length).toBeGreaterThan(0)
  expect(messages.some(item => item.text === 'Session unavailable')).toBe(true)
  expect(tasks.failures).toHaveLength(1)
  expect(tasks.failures[0]?.message).toBe('Session unavailable')
  expect(commands.classifyBranchHygiene).toHaveBeenCalledTimes(1)
})
