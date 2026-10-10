import { reactive } from 'vue'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPreviewComparisonPanel from '@/components/organisms/GcPreviewComparisonPanel.vue'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY } from '@/constants/preview'

const store = vi.hoisted(() => ({ records: {} as Record<string, unknown>, stop: vi.fn(), open: vi.fn() }))
const api = vi.hoisted(() => ({ savePreviewProposal: vi.fn(), authorizePreviewConfiguration: vi.fn(),
  revokePreviewAuthorization: vi.fn() }))
const routes = vi.hoisted(() => ({ before: vi.fn(), after: vi.fn() }))
vi.mock('@/stores/preview', () => ({ usePreviewStore: () => store }))
vi.mock('@/api/preview', () => api)
vi.mock('@/components/atoms/GcModal.vue', async () => {
  const { defineComponent, h } = await import('vue')
  return { default: defineComponent({
    props: { open: Boolean },
    setup(props, { slots }) { return () => props.open ? h('div', slots.default?.()) : null },
  }) }
})
vi.mock('@/components/organisms/GcPreviewPanel.vue', async () => {
  const { defineComponent, h } = await import('vue')
  return { default: defineComponent({
    name: 'GcPreviewPanel',
    props: ['tabId', 'revision', 'sideLabel', 'comparisonStale', 'startAllowed', 'comparisonViewport', 'browserVisible'],
    setup(props, { expose }) {
      expose({ openRoute: (path: string) => props.sideLabel === PREVIEW_COPY.before
        ? routes.before(path) : routes.after(path) })
      return () => h('div', { 'data-side': props.sideLabel }, [
        h('span', (store.records[props.tabId as string] as { unavailable?: string } | undefined)?.unavailable === 'repository'
          ? PREVIEW_COPY.unavailableReason('repository') : props.revision as string),
        h('button', { onClick: () => store.open(props.tabId as string) }, PREVIEW_COPY.retry),
      ])
    },
  }) }
})

const BASE = 'a'.repeat(40)
const HEAD = 'b'.repeat(40)
const NEXT_HEAD = 'c'.repeat(40)
const props = { tabId: 'review', repositoryPath: '/repository', pullRequestId: 'pull:1',
  baseRevision: BASE, headRevision: HEAD }
const baseId = `review:preview:before:${BASE}`
const headId = `review:preview:after:${HEAD}`

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  store.records = reactive({})
  store.stop.mockResolvedValue(true)
  store.open.mockImplementation(async (id: string) => {
    const before = store.records[id] as Record<string, unknown>
    const after = store.records[headId] as { settings: unknown }
    store.records[id] = { ...before, settings: after.settings, unavailable: null, error: null }
  })
  api.savePreviewProposal.mockResolvedValue(undefined)
  api.authorizePreviewConfiguration.mockResolvedValue(undefined)
  api.revokePreviewAuthorization.mockResolvedValue(undefined)
  routes.before.mockResolvedValue('notFoundByProbe')
  routes.after.mockResolvedValue('available')
})

describe('GcPreviewComparisonPanel', () => {
  it.each([
    ['sideBySide', null],
    ['before', 'preview.show-before'],
    ['after', 'preview.show-after'],
  ] as const)('keeps each failed side reachable and retries that side from %s view', async (_view, selector) => {
    store.records[baseId] = { unavailable: null }
    store.records[headId] = { unavailable: null }
    store.open.mockImplementation(async (id: string) => {
      const record = store.records[id] as { unavailable: string | null }
      record.unavailable = null
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    if (selector !== null) await wrapper.get(`[data-ui="${selector}"]`).trigger('click')

    const base = store.records[baseId] as { unavailable: string | null }
    const head = store.records[headId] as { unavailable: string | null }
    base.unavailable = 'repository'
    head.unavailable = 'repository'
    await flushPromises()

    for (const action of ['preview.show-both', 'preview.show-before', 'preview.show-after']) {
      expect(wrapper.get(`[data-ui="${action}"]`).isVisible()).toBe(true)
    }
    const first = selector === 'preview.show-after' ? 'after' : 'before'
    const second = first === 'before' ? 'after' : 'before'
    const firstId = first === 'before' ? baseId : headId
    const secondId = second === 'before' ? baseId : headId
    const firstSide = wrapper.get(`[data-ui="preview.${first}"]`)
    expect(firstSide.isVisible()).toBe(true)
    expect(firstSide.text()).toContain(PREVIEW_COPY.unavailableReason('repository'))
    await firstSide.get('button').trigger('click')
    await flushPromises()
    expect(store.open).toHaveBeenCalledWith(firstId)
    expect(store.open).not.toHaveBeenCalledWith(secondId)
    expect(firstSide.text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))

    await wrapper.get(`[data-ui="preview.show-${second}"]`).trigger('click')
    await flushPromises()
    const secondSide = wrapper.get(`[data-ui="preview.${second}"]`)
    expect(secondSide.isVisible()).toBe(true)
    expect(secondSide.text()).toContain(PREVIEW_COPY.unavailableReason('repository'))
    await secondSide.get('button').trigger('click')
    await flushPromises()
    expect(store.open).toHaveBeenCalledWith(secondId)
    expect(secondSide.text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(wrapper.find('.comparison-route').exists()).toBe(true)
  })

  it.each(['base', 'head'] as const)('hides comparison guidance and an earlier error when %s becomes unavailable, then recovers', async side => {
    const settings = { proposal: { requirements: [{ name: 'database', seedData: true }] }, localAuthorization: null }
    store.records[baseId] = { identity: { revision: BASE }, settings: null, unavailable: null, session: null }
    store.records[headId] = { settings, unavailable: null, session: null }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    api.savePreviewProposal.mockRejectedValueOnce(new Error('save failed'))
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.configuration-error"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
    store.records[baseId] = { settings, unavailable: null, session: null }
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.configuration-comparison"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.data-difference"]').exists()).toBe(true)
    expect(wrapper.find('.comparison-route').exists()).toBe(true)
    expect(wrapper.text()).toContain(PREVIEW_COPY.independentState)

    const record = store.records[side === 'base' ? baseId : headId] as { unavailable: string | null }
    record.unavailable = 'repository'
    await flushPromises()

    expect(wrapper.find('[data-ui="preview.configuration-comparison"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.data-difference"]').exists()).toBe(false)
    expect(wrapper.find('.comparison-route').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(PREVIEW_COPY.independentState)
    expect(wrapper.find('[data-ui="preview.configuration-error"]').exists()).toBe(false)
    expect(wrapper.text()).toContain(PREVIEW_COPY.unavailableReason('repository'))
    expect(routes.before).not.toHaveBeenCalled()
    expect(routes.after).not.toHaveBeenCalled()

    record.unavailable = null
    await flushPromises()
    expect(wrapper.find('.comparison-route').exists()).toBe(true)
    expect(wrapper.text()).toContain(PREVIEW_COPY.independentState)
    expect(wrapper.find('[data-ui="preview.configuration-comparison"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.data-difference"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="preview.configuration-error"]').exists()).toBe(false)
  })

  it('discards a configuration copy that settles after repository loss and recovery', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    store.records[baseId] = { identity, settings: null, unavailable: null }
    store.records[headId] = { settings: { proposal, localAuthorization: null }, unavailable: null }
    let finishSave: (() => void) | undefined
    api.savePreviewProposal.mockReturnValueOnce(new Promise<void>(resolve => { finishSave = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(finishSave).toBeDefined()
    const base = store.records[baseId] as { unavailable: string | null }
    base.unavailable = 'repository'
    await flushPromises()
    base.unavailable = null
    await flushPromises()
    finishSave?.()
    await flushPromises()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-error"]').exists()).toBe(false)
  })

  it('routes the review toolbar through confirmed comparison close', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/views/GcReviewWorkspaceView.vue'), 'utf8')

    expect(source).toMatch(/if \(previewOpen\.value\) \{ closePreview\(\); return \}/)
    expect(source).toMatch(/await previewPane\.value\.closeComparison\(\)/)
    expect(source).toContain('@close="onPreviewClosed"')
  })

  it('allows the workspace toolbar to close only after both guests confirm stopping', async () => {
    store.records[baseId] = { session: { phase: 'running', guestRunning: true } }
    store.records[headId] = { session: { phase: 'ready', guestRunning: true } }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()

    expect(wrapper.emitted('close')).toBeUndefined()
    expect(wrapper.find('[data-ui="preview.stop-required"]').exists()).toBe(true)

    await wrapper.vm.closeComparison()

    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps the comparison mounted until both preview guests confirm stopping', async () => {
    store.records[baseId] = { session: { phase: 'running', guestRunning: true } }
    store.records[headId] = { session: { phase: 'ready', guestRunning: true } }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()

    expect(wrapper.emitted('close')).toBeUndefined()
    expect(wrapper.get('[data-ui="preview.stop-required"]').text()).toBe(PREVIEW_COPY.stopRequired)
    const retainedPanels = wrapper.findAllComponents(GcPreviewPanel)
    expect(retainedPanels.length).toBeGreaterThan(0)
    expect(retainedPanels).toHaveLength(2)

    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()

    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps a stopped predecessor in the retry set while a newer start is unconfirmed', async () => {
    store.records[headId] = { session: { phase: 'stopped', guestRunning: false, generation: 1 },
      startPendingConfirmation: true }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(store.stop).toHaveBeenCalledWith(headId)
    expect(wrapper.find('[data-ui="preview.stop-required"]').exists()).toBe(true)

    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps an unavailable polled guest in the stop set until retry confirms it', async () => {
    store.records[baseId] = { session: { phase: 'failed', guestRunning: null, generation: 1 },
      unavailable: 'workspace', stopPendingConfirmation: true }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(wrapper.find('[data-ui="preview.retry-stop"]').exists()).toBe(true)

    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('blocks immediate close after a rejected start until the unknown guest is stopped', async () => {
    store.records[baseId] = { identity: { revision: BASE }, session: null,
      unavailable: 'session', unavailableFromSessionLookup: true,
      startPendingConfirmation: true, loading: false, sessionLookups: 0 }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(wrapper.find('[data-ui="preview.retry-stop"]').exists()).toBe(true)

    store.records[baseId] = { identity: { revision: BASE },
      session: { phase: 'running', guestRunning: true, generation: 1 },
      unavailable: null, startPendingConfirmation: false }
    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps a failed stop retryable when a late lookup reports an idle session', async () => {
    store.records[baseId] = { identity: { revision: BASE }, session: null,
      unavailable: 'session', unavailableFromSessionLookup: true,
      startPendingConfirmation: true, loading: false, sessionLookups: 0 }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(wrapper.emitted('close')).toBeUndefined()

    store.records[baseId] = { identity: { revision: BASE }, session: null,
      unavailable: null, unavailableFromSessionLookup: false,
      startPendingConfirmation: false, loading: false, sessionLookups: 0 }
    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(2)
    expect(store.stop).toHaveBeenLastCalledWith(baseId)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('blocks close after an unavailable opening lookup until the guest is stopped', async () => {
    store.records[baseId] = { identity: { revision: BASE }, session: null,
      unavailable: 'storage', unavailableFromSessionLookup: true,
      loading: false, sessionLookups: 0 }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(wrapper.emitted('close')).toBeUndefined()

    store.records[baseId] = { identity: { revision: BASE },
      session: { phase: 'running', guestRunning: true, generation: 1 }, unavailable: null }
    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('waits for an opening session lookup before confirming comparison close', async () => {
    store.records[baseId] = { identity: { revision: BASE }, session: null, unavailable: null,
      loading: true, sessionLookups: 1 }
    store.stop.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(wrapper.emitted('close')).toBeUndefined()
    expect(store.stop).toHaveBeenCalledWith(baseId)

    store.records[baseId] = { identity: { revision: BASE }, session: { phase: 'running', guestRunning: true },
      unavailable: null, loading: false, sessionLookups: 0 }
    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('closes after an opening session lookup confirms absence', async () => {
    store.records[baseId] = { identity: { revision: BASE }, session: null, unavailable: null,
      loading: true, sessionLookups: 1 }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.vm.closeComparison()
    expect(wrapper.emitted('close')).toBeUndefined()
    store.records[baseId] = { identity: { revision: BASE }, session: null, unavailable: null,
      loading: false, sessionLookups: 0 }
    await wrapper.get('[data-ui="preview.retry-stop"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('keeps the old revision pair when a guest refuses to stop', async () => {
    store.records[baseId] = { session: { phase: 'running', guestRunning: true } }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.setProps({ headRevision: NEXT_HEAD })

    await wrapper.get('[data-ui="preview.refresh-pair"]').trigger('click')
    await flushPromises()

    const retainedPanels = wrapper.findAllComponents(GcPreviewPanel)
    expect(retainedPanels.length).toBeGreaterThan(0)
    expect(retainedPanels.map(panel => panel.props('revision'))).toEqual([BASE, HEAD])
    expect(wrapper.find('[data-ui="preview.stop-required"]').exists()).toBe(true)
  })

  it('uses one shared session when Before and After have the same OID', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: HEAD } })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(1)
    expect(sides[0]?.props('revision')).toBe(HEAD)
    expect(sides[0]?.props('tabId')).toBe(headId)
    expect(sides[0]?.props('sideLabel')).toBe(PREVIEW_COPY.identicalRevisions)
    expect(wrapper.get('[data-ui="preview.identical-revisions"]').text()).toBe(PREVIEW_COPY.sharedSession)
    expect(wrapper.find('[data-ui="preview.before"]').exists()).toBe(false)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalled()
    wrapper.unmount()
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('keeps the exact before and after commits when the PR is force pushed', async () => {
    store.records[headId] = { session: { phase: 'ready', identity: { revision: HEAD }, generation: 2 } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.setProps({ headRevision: NEXT_HEAD })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    expect(sides[0]?.props('revision')).toBe(BASE)
    expect(sides[1]?.props('revision')).toBe(HEAD)
    expect(sides.every(side => side.props('comparisonStale') === true)).toBe(true)
    expect(store.records[headId]).toMatchObject({ session: { identity: { revision: HEAD }, generation: 2 } })
    expect(store.stop).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="preview.stale-pair"]').text()).toBe(PREVIEW_COPY.stalePair)
    await wrapper.get('[data-ui="preview.refresh-pair"]').trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalledWith(baseId)
    expect(store.stop).toHaveBeenCalledWith(headId)
    expect(wrapper.findAllComponents(GcPreviewPanel)[1]?.props('revision')).toBe(NEXT_HEAD)
  })

  it('shows an unavailable base while the head stays independently available', () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: null } })
    expect(wrapper.get('[data-ui="preview.before"]').text()).toContain(PREVIEW_COPY.baseAbsent)
    expect(wrapper.get('[data-ui="preview.after"]').text()).toContain(HEAD)
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(1)
  })

  it('keeps an absent base unmounted while the head repository is unavailable', () => {
    store.records[headId] = { identity: null, settings: null, session: null, unavailable: 'repository', error: null }
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: null } })
    expect(wrapper.get('[data-ui="preview.before"]').text()).toContain(PREVIEW_COPY.baseAbsent)
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(1)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('revision')).toBe(HEAD)
  })

  it('keeps both panels mounted while switching sides and shares the selected viewport', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    sides[0]?.vm.$emit('viewportChange', 'mobile')
    await flushPromises()
    const matched = wrapper.findAllComponents(GcPreviewPanel)
    expect(matched).toHaveLength(2)
    expect(matched.map(side => side.props('comparisonViewport'))).toEqual(['mobile', 'mobile'])
    await wrapper.get('[data-ui="preview.show-after"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(false)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('browserVisible')).toBe(false)
    await wrapper.get('[data-ui="preview.show-before"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(false)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('browserVisible')).toBe(true)
    await wrapper.get('[data-ui="preview.show-both"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel).map(side => side.element)).toEqual(sides.map(side => side.element))
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('does not let one side failure or unequal readiness tear down the other', async () => {
    store.records[baseId] = { unavailable: 'workspace', session: null, starting: false }
    store.records[headId] = { unavailable: null, session: { phase: 'ready' }, starting: false }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    expect(store.stop).not.toHaveBeenCalled()
    expect(sides[0]?.props('startAllowed')).toBe(false)
    await wrapper.get('[data-ui="preview.show-after"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(false)
    await wrapper.get('[data-ui="preview.show-before"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('copies the authorized head configuration to the exact base on request', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: null }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null })
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('drops a late configuration copy after the review pair changes', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    store.records[baseId] = { identity, settings: null }
    store.records[headId] = { settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    let finishSave: (() => void) | undefined
    api.savePreviewProposal.mockReturnValueOnce(new Promise<void>(resolve => { finishSave = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(finishSave).toBeDefined()
    await wrapper.setProps({ headRevision: NEXT_HEAD })
    finishSave?.()
    await flushPromises()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
  })

  it('confirms before replacing an outdated Before configuration and authorization', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const oldProposal = { image: 'sha256:old', toolchain: 'old', requirements: [] }
    const proposal = { image: 'sha256:new', toolchain: 'new', requirements: [] }
    const oldAuthorization = { proposalSha256: 'old', secretRefs: [], allowedRequirements: [] }
    const localAuthorization = { proposalSha256: 'new', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal: oldProposal, localAuthorization: oldAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text()).toBe(PREVIEW_COPY.configurationDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').text()).toBe(PREVIEW_COPY.confirmOverwrite)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.cancel-overwrite"]').trigger('click')
    expect(wrapper.find('[data-ui="preview.confirm-overwrite"]').exists()).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null })
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
  })

  it('revokes Before approval when copying an unauthorized After configuration', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null })
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledTimes(1)
    expect(api.savePreviewProposal.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('stops a running Before session before revoking its approval', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: { phase: 'running' }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, session: { phase: 'stopped' } }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(1)
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledTimes(1)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.savePreviewProposal.mock.invocationCallOrder[0]!)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(store.records[baseId]).toMatchObject({ session: { phase: 'stopped' } })
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('waits for the opening Before session lookup before copying approval', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: null, loading: true, sessionLookups: 1 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: { phase: 'running', guestRunning: true }, loading: false, sessionLookups: 0 }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, session: { phase: 'stopped', guestRunning: false } }
      return true
    })
    await flushPromises()
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
  })

  it('holds an open copy confirmation during a later Before session lookup', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: null, loading: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    const before = store.records[baseId] as Record<string, unknown>
    before.sessionLookups = 1
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    before.session = { phase: 'running', guestRunning: true }
    before.sessionLookups = 0
    store.stop.mockImplementationOnce(async (id: string) => {
      const current = store.records[id] as Record<string, unknown>
      store.records[id] = { ...current, session: { phase: 'stopped', guestRunning: false } }
      return true
    })
    await flushPromises()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
  })

  it('keeps approval when a Before lookup starts during its stop', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: { phase: 'running', guestRunning: true }, loading: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, session: { phase: 'stopped', guestRunning: false }, sessionLookups: 1 }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('keeps approval after a settled unavailable Before session lookup', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: null, unavailable: null, loading: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    const before = store.records[baseId] as Record<string, unknown>
    before.unavailable = 'storage'
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalled()
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    before.unavailable = null
    before.error = PREVIEW_COPY.error
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
  })

  it('keeps approval when Before becomes unavailable while stopping its guest', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: { phase: 'running', guestRunning: true }, unavailable: null, loading: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, session: null, unavailable: 'storage' }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('keeps approval when the Before lookup fails during proposal save', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      session: null, unavailable: null, loading: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    api.savePreviewProposal.mockImplementationOnce(async () => {
      const before = store.records[baseId] as Record<string, unknown>
      before.unavailable = 'storage'
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('keeps approval when a running Before session cannot be stopped', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    session: { phase: 'running' }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it.each([
    { phase: 'stopping', guestRunning: false },
    { phase: 'failed', guestRunning: true },
  ])('keeps approval while Before is $phase and cannot be stopped', async ({ phase, guestRunning }) => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    session: { phase, guestRunning }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
  })

  it('blocks a new Before start while stopping it for a copy', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    session: { phase: 'running' }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    let finishStop!: (stopped: boolean) => void
    store.stop.mockReturnValueOnce(new Promise<boolean>(resolve => { finishStop = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('startAllowed')).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    finishStop(false)
    await flushPromises()
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('startAllowed')).toBe(true)
  })

  it('does not report a copy when Before becomes unavailable during reload', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
    const replacement = { image: 'sha256:replacement', toolchain: 'replacement', requirements: [] }
    store.records[headId] = { settings: { proposal: replacement, localAuthorization: null } }
    await flushPromises()
    store.open.mockImplementationOnce(async (id: string) => {
      store.records[id] = { identity: null, settings: null, session: null, unavailable: 'repository', error: null }
    })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.records[baseId]).toMatchObject({ unavailable: 'repository', settings: null })
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.configuration-error"]').exists()).toBe(false)
  })

  it('does not report a copy when Before reloads an outdated configuration', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const oldProposal = { image: 'sha256:old', toolchain: 'old', requirements: [] }
    const proposal = { image: 'sha256:new', toolchain: 'new', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal: oldProposal, localAuthorization: null } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.open.mockImplementationOnce(async (id: string) => {
      store.records[id] = { identity, settings: { proposal: oldProposal, localAuthorization: null },
        session: null, unavailable: 'session', error: null }
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('does not report a copy when the reloaded Before session is unavailable', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.open.mockImplementationOnce(async (id: string) => {
      const after = store.records[headId] as { settings: unknown }
      store.records[id] = { identity, settings: after.settings,
        session: null, unavailable: 'session', error: null }
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('shows matching configuration with different local approval', () => {
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { settings: { proposal, localAuthorization: null } }
    store.records[headId] = { settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
  })

  it('does not report a copy when revoking Before approval fails', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    api.revokePreviewAuthorization.mockRejectedValue(new Error('unavailable'))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.get('[role="status"]').text()).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('hides the copy action when both proposals match', () => {
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'new', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity: { revision: BASE },
      settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text()).toBe(PREVIEW_COPY.configurationMatch)
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
  })

  it('confirms copying different authorization when proposals match', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const oldAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: ['old'] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: ['new'] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization: oldAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').text()).toBe(PREVIEW_COPY.confirmOverwrite)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null })
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
  })

  it('probes the same route independently and reports advisory not found and available sides', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.routeToSync}"]`).setValue('/new-component')
    const syncButton = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.syncRoute)
    expect(syncButton).toBeDefined()
    await syncButton?.trigger('click')
    await flushPromises()
    expect(routes.before).toHaveBeenCalledWith('/new-component')
    expect(routes.after).toHaveBeenCalledWith('/new-component')
    await expect(routes.before.mock.results[0]?.value).resolves.toBe('notFoundByProbe')
    await expect(routes.after.mock.results[0]?.value).resolves.toBe('available')
  })

  it('stops both disposable sessions during teardown', async () => {
    store.records[baseId] = { session: { phase: 'running', guestRunning: true } }
    store.records[headId] = { session: { phase: 'ready', guestRunning: true } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(store.stop).toHaveBeenCalledWith(headId)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })
})
