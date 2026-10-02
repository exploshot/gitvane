import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'

describe('GcWorkspaceToolbar', () => {
  it('renders as a header-landmark island with the shared toolbar identity', () => {
    const wrapper = mount(GcWorkspaceToolbar)
    expect(wrapper.element.tagName).toBe('HEADER')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['gc-island', 'workspace-toolbar']))
    expect(wrapper.attributes('data-ui')).toBe('workspace.toolbar')
    expect(wrapper.findComponent(GcIsland).exists()).toBe(true)
  })

  it('projects arbitrary toolbar content through its default slot unchanged', () => {
    const wrapper = mount(GcWorkspaceToolbar, {
      slots: { default: '<h1 data-title>Repository</h1><button data-action>Fetch</button>' },
    })
    expect(wrapper.find('[data-title]').text()).toBe('Repository')
    expect(wrapper.find('[data-action]').text()).toBe('Fetch')
  })

  it('merges a view-supplied class alongside the shared toolbar class', () => {
    const wrapper = mount(GcWorkspaceToolbar, { attrs: { class: 'repo-toolbar' } })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['gc-island', 'workspace-toolbar', 'repo-toolbar']))
  })
})
