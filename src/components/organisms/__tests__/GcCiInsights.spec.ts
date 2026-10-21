import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcCiInsights from '@/components/organisms/GcCiInsights.vue'
import { CiInsightsApiError } from '@/api/ciInsights'
import { CI_INSIGHTS_COPY } from '@/constants/ciInsights'
import { MESSAGE_DEDUPE_WINDOW_MS } from '@/constants/messages'

const commands = vi.hoisted(() => ({ getCiInsights: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repository = { connectionId: 'account-1', remoteId: 'repo-1', fullPath: 'team/project', webUrl: '', canWrite: false }

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('GcCiInsights', () => {
  it('renders flake rate, duration trend and slowest jobs from IPC', async () => {
    commands.getCiInsights.mockResolvedValue({ status: 'ok', data: { kind: 'ready', data: {
      repositoryId: 'account-1:repo-1', branch: 'main', observedAttempts: 3,
      checks: [{ name: 'build', observedHeads: 2, flakyHeads: 1, flakeRatePercent: 50,
        durationTrend: [{ headOid: 'a'.repeat(40), completedAtSeconds: 1_700_000_000, durationSeconds: 30 }] }],
      slowestJobs: [{ name: 'build', headOid: 'a'.repeat(40), durationSeconds: 30 }],
    } } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect(commands.getCiInsights).toHaveBeenCalledWith(repository, 7)
    expect(wrapper.find('[data-ui="ci-insights.sample"]').text()).toContain('3 observed attempts')
    expect(wrapper.text()).toContain('50%')
    expect(wrapper.text()).toContain('30s')
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(false)
  })

  it('loads provider CI without a linked local repository path', async () => {
    commands.getCiInsights.mockResolvedValue({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'noCheckHistory' },
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: null } })
    await flushPromises()
    expect(commands.getCiInsights).toHaveBeenCalledWith(repository, 7)
    expect(wrapper.text()).not.toContain(CI_INSIGHTS_COPY.unavailable.noCheckHistory)
    expect(useMessagesStore().items.some(item => item.text === CI_INSIGHTS_COPY.unavailable.noCheckHistory)).toBe(true)
  })

  it('shows typed unavailable data and ignores a late response for another repository', async () => {
    let resolveOld: (value: unknown) => void = () => {}
    commands.getCiInsights.mockReturnValueOnce(new Promise(resolve => { resolveOld = resolve }))
    commands.getCiInsights.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'providerUnavailable' },
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await wrapper.setProps({ repository: { ...repository, remoteId: 'repo-2' } })
    await flushPromises()
    resolveOld({ status: 'ok', data: { kind: 'ready', data: {
      repositoryId: 'account-1:repo-1', branch: 'main', observedAttempts: 1,
      checks: [], slowestJobs: [],
    } } })
    await flushPromises()
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('The provider is unavailable')
    expect(useMessagesStore().items.some(item => item.text.includes('provider is unavailable'))).toBe(true)
    expect(wrapper.find('[data-ui="ci-insights.sample"]').exists()).toBe(false)
  })

  it('preserves a typed CI validation failure instead of reporting provider loss', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: 'Invalid check history',
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.severity === 'error' && item.text === 'Invalid check history')).toHaveLength(1)
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(false)
  })

  it('keeps distinct failure messages when the same CI consumer remounts after the window', async () => {
    commands.getCiInsights.mockResolvedValue({ status: 'error', error: {
      code: 'validation', message: 'Invalid check history',
    } })
    const first = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const timestamp = messages.items[0]?.timestamp
    if (timestamp === undefined) throw new Error('Missing CI failure message')
    first.unmount()
    const now = vi.spyOn(Date, 'now').mockReturnValue(timestamp + MESSAGE_DEDUPE_WINDOW_MS + 1)
    const second = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    now.mockRestore()
    expect(commands.getCiInsights).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(2)
    expect(messages.items.map(item => item.count)).toEqual([1, 1])
    second.unmount()
  })

  it('renders unavailable for a typed missing CI repository', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_found', message: 'Repository removed',
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="ci-insights.failure"]').exists()).toBe(false)
  })

  it.each(['The pull request was deleted', 'The repository was deleted'])(
    'preserves a provider 404 as a failure regardless of its message (%s)', async message => {
      commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
        code: 'provider_not_found', message,
      } })
      const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
      await flushPromises()
      expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(message)
      expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(false)
    },
  )

  it('renders a typed deleted repository result from CI collection', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'repositoryUnavailable' },
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').text()).toBe('')
    expect(useMessagesStore().items.some(item => item.text === CI_INSIGHTS_COPY.unavailable.repositoryUnavailable)).toBe(true)
    expect(wrapper.find('[data-ui="ci-insights.failure"]').exists()).toBe(false)
  })

  it('renders a typed remote session result from CI collection', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'remoteSession' },
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').text()).not.toContain('remote session')
    expect(wrapper.find('[data-ui="ci-insights.failure"]').exists()).toBe(false)
  })

  it.each(['remote_session_unavailable', 'remote_peer_closed'])(
    'renders unavailable when the remote session closes during a CI read (%s)', async code => {
      commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
        code, message: 'Remote session closed',
      } })
      const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
      await flushPromises()
      expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(true)
      expect(wrapper.find('[data-ui="ci-insights.unavailable"]').text()).not.toContain('remote session')
      expect(wrapper.find('[data-ui="ci-insights.failure"]').exists()).toBe(false)
    },
  )

  it('keeps a CI transport mismatch as a failure', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Remote result mismatch',
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('Remote result mismatch')
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(false)
  })

  it('preserves a session scope refusal on a CI read', async () => {
    commands.getCiInsights.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository access denied',
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('Repository access denied')
    expect(wrapper.find('[data-ui="ci-insights.unavailable"]').exists()).toBe(false)
  })

  it('keeps a newer CI result after an older request rejects', async () => {
    let rejectOld: (reason: unknown) => void = () => {}
    commands.getCiInsights.mockReturnValueOnce(new Promise((_resolve, reject) => { rejectOld = reject }))
    commands.getCiInsights.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'noCheckHistory' },
    } })
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await wrapper.setProps({ number: 8 })
    await flushPromises()
    rejectOld(new CiInsightsApiError({ code: 'validation', message: 'Old request failed' }))
    await flushPromises()
    expect(wrapper.find('[data-ui="ci-insights.failure"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(CI_INSIGHTS_COPY.unavailable.noCheckHistory)
    expect(useMessagesStore().items.some(item => item.text === CI_INSIGHTS_COPY.unavailable.noCheckHistory)).toBe(true)
  })

  it('keeps a pending provider CI result when its local repository path disappears', async () => {
    let resolveOld: (value: unknown) => void = () => {}
    commands.getCiInsights.mockReturnValueOnce(new Promise(resolve => { resolveOld = resolve }))
    const wrapper = mount(GcCiInsights, { props: { repository, number: 7, repoPath: '/repo' } })
    await wrapper.setProps({ repoPath: null })
    resolveOld({ status: 'ok', data: { kind: 'ready', data: {
      repositoryId: 'account-1:repo-1', branch: 'main', observedAttempts: 1,
      checks: [], slowestJobs: [],
    } } })
    await flushPromises()
    expect(commands.getCiInsights).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="ci-insights.sample"]').text()).toContain('1 observed attempt')
  })
})
