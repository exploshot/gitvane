import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackImportOffer from '@/components/molecules/GcStackImportOffer.vue'
import { STACK_COPY } from '@/constants/stacks'
import { useStacksStore } from '@/stores/stacks'
import { graphiteImportPreviewFixture, GRAPHITE_TOOL } from '@/tests/support/stackFixtures'

vi.mock('@/types/generated/bindings', () => ({ commands: {} }))

enableAutoUnmount(afterEach)

const REPO_PATH = '/qa/import-offers'

describe('foreign stack import offer priority', () => {
  beforeEach(() => { setActivePinia(createPinia()) })

  it('shows a pending import before the handoff and exposes Dismiss when the offer is dismissed', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const preview = graphiteImportPreviewFixture()
    state.showHandoffNotice = true
    state.handoffTool = 'ghStack'
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview }
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })

    expect(wrapper.find('[data-ui="stacks.import-offer"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="stacks.import-handoff"]').exists()).toBe(false)
    await wrapper.get('[data-stack-dismiss-import]').trigger('click')
    expect(wrapper.get('[data-stack-dismiss-handoff]').text()).toBe('Dismiss')
    expect(STACK_COPY.importHandoffDismiss).toBe('Dismiss')
    await wrapper.get('[data-stack-dismiss-handoff]').trigger('click')
    expect(state.showHandoffNotice).toBe(false)
  })

  it('resets an open preview when advancing to another tool', async () => {
    const store = useStacksStore()
    const state = store.repoState(REPO_PATH)
    const first = graphiteImportPreviewFixture()
    const second = graphiteImportPreviewFixture({ snapshot: { ...first.snapshot, tool: 'gitButler', digest: 'second-tool' } })
    state.importDetection = { kind: 'importable', tool: GRAPHITE_TOOL, preview: first }
    state.pendingImports = [{ kind: 'importable', tool: 'gitButler', preview: second }]
    const wrapper = mount(GcStackImportOffer, { props: { repoPath: REPO_PATH } })
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(true)

    store.dismissImportOffer(REPO_PATH)
    await flushPromises()

    expect(wrapper.find('[data-ui="stacks.import-preview"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-open-import-preview]').exists()).toBe(true)
  })
})
