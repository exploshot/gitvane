import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import GcAgentWorkerConsole from '@/components/organisms/GcAgentWorkerConsole.vue'
import { AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import type { AgentRecordedLogPhase } from '@/constants/agentRuns'
import { AGENT_TEST_RUN_ID } from '@/tests/support/agentRunFixtures'
import { useMessagesStore } from '@/stores/messages'

enableAutoUnmount(afterEach)
beforeEach(() => { setActivePinia(createPinia()) })

const EMPTY_STATE = '[data-ui="agent-workspace.console.empty"]'
const LINES = '[data-ui="agent-workspace.console.lines"]'

function consoleWith(overrides: { phase: AgentRecordedLogPhase; text?: string; partialArtifacts?: boolean; runUnavailable?: boolean }) {
  return mount(GcAgentWorkerConsole, { props: {
    context: 'workbench', runId: AGENT_TEST_RUN_ID, historyPhase: 'ready',
    log: { phase: overrides.phase, text: overrides.text ?? '' },
    partialArtifacts: overrides.partialArtifacts ?? false, loadingMore: false, runUnavailable: overrides.runUnavailable ?? false,
  } })
}

describe('GcAgentWorkerConsole Output empty state', () => {
  it('shows the empty state and no message for a run without a recorded log', () => {
    const wrapper = consoleWith({ phase: 'empty' })
    expect(wrapper.findAll(EMPTY_STATE)).toHaveLength(1)
    expect(wrapper.get(EMPTY_STATE).text()).toContain(AGENT_WORKBENCH_COPY.noRecordedLog)
    expect(wrapper.find(LINES).exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each([
    ['ready log', { phase: 'ready', text: 'line' }],
    ['unavailable log', { phase: 'unavailable' }],
    ['partial artifact history', { phase: 'empty', partialArtifacts: true }],
    ['unavailable run', { phase: 'empty', runUnavailable: true }],
    ['loading log', { phase: 'loading' }],
  ] as const)('keeps the log surface for %s', (_name, overrides) => {
    const wrapper = consoleWith(overrides)
    expect(wrapper.find(EMPTY_STATE).exists()).toBe(false)
    expect(wrapper.findAll(LINES)).toHaveLength(1)
  })
})
