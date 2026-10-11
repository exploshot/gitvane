import { defineComponent, h } from 'vue'
import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import { useAgentWorkspace } from '@/composables/useAgentWorkspace'
import { AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import { agentRun } from '@/tests/support/agentRunFixtures'

describe('useAgentWorkspace', () => {
  it('labels runs and groups failed work for attention', () => {
    let state!: ReturnType<typeof useAgentWorkspace>
    const wrapper = mount(defineComponent({
      setup() { state = useAgentWorkspace(); return () => h('div') },
    }), { global: { plugins: [createPinia()] } })
    const run = agentRun({ state: 'failed', displayName: null })
    expect(state.runTitle(run)).toContain(AGENT_WORKBENCH_COPY.runKinds[run.kind])
    expect(state.runGroup(run)).toBe(AGENT_WORKBENCH_COPY.attention)
    wrapper.unmount()
  })
})
