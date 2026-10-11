import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import { computed, defineComponent } from 'vue'
import { useSidebarTreeNavigation } from '@/composables/useSidebarTreeNavigation'
import { useWorkspaceStore } from '@/stores/workspace'

describe('useSidebarTreeNavigation', () => {
  it('expands a requested section and opens a collapsed sidebar', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const setExpanded = vi.fn()
    const toggleCollapsed = vi.fn()
    const rows = computed(() => [{ kind: 'section', key: 'section:local', depth: 0, expanded: false }])
    let tree!: ReturnType<typeof useSidebarTreeNavigation>
    const wrapper = mount(defineComponent({ setup() {
      tree = useSidebarTreeNavigation({ rows, workspace: useWorkspaceStore(),
        props: { collapsed: true, submoduleState: 'ready' }, setExpanded,
        worktreeLoadState: () => 'ready', toggleCollapsed,
      } as unknown as Parameters<typeof useSidebarTreeNavigation>[0])
      return () => null
    } }), { global: { plugins: [pinia] } })
    expect(rows.value.length).toBeGreaterThan(0)
    tree.openSection('local')
    expect(setExpanded).toHaveBeenCalledWith('section:local', true)
    expect(toggleCollapsed).toHaveBeenCalledOnce()
    wrapper.unmount()
  })
})
