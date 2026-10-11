import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'
import { useSidebarWorktreeOwners } from '@/composables/useSidebarWorktreeOwners'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

describe('useSidebarWorktreeOwners', () => {
  it('does not open an unowned worktree run', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const shell = useShellStore()
    const open = vi.spyOn(shell, 'openAgentRun')
    let owners!: ReturnType<typeof useSidebarWorktreeOwners>
    const wrapper = mount(defineComponent({ setup() {
      owners = useSidebarWorktreeOwners(useRepositoryStore(), shell)
      return () => null
    } }), { global: { plugins: [pinia] } })
    await owners.openOwnerRun('/repo/worktree', undefined)
    expect(Object.keys(owners.agentRunOwners.value)).toHaveLength(0)
    expect(open).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})
