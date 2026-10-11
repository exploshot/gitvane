import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'

describe('GcEmptyState', () => {
  it('keeps actions in a separate aligned row for the default inline layout', () => {
    const wrapper = mount(GcEmptyState, {
      props: { icon: 'agents', line: 'Nothing here', detail: 'Try again.' },
      slots: { default: '<button>Retry</button>' },
    })
    expect(wrapper.classes()).toContain('gc-empty-state--inline')
    expect(wrapper.get('.gc-empty-state-copy p').text()).toBe('Nothing here')
    expect(wrapper.findAll('.gc-empty-state-copy p')[1]?.text()).toBe('Try again.')
    expect(wrapper.get('.gc-empty-state-actions').element.parentElement).toBe(wrapper.element)
    expect(wrapper.get('.gc-empty-state-actions button').text()).toBe('Retry')
  })

  it('stacks the icon, copy and centered actions for the stage layout', () => {
    const wrapper = mount(GcEmptyState, {
      props: { icon: 'agents', line: 'No runs', detail: 'Run this flow.', layout: 'stage' },
      slots: { default: '<button>Run flow</button>' },
    })
    expect(wrapper.classes()).toContain('gc-empty-state--stage')
    expect(wrapper.get('.gc-empty-state-message').element.firstElementChild?.tagName.toLowerCase()).toBe('svg')
    expect(wrapper.get('.gc-empty-state-message').element.lastElementChild?.classList.contains('gc-empty-state-copy')).toBe(true)
    expect(wrapper.get('.gc-empty-state-actions').element.parentElement).toBe(wrapper.element)
  })

  it('renders a semantic heading when the empty state leads a panel', () => {
    const wrapper = mount(GcEmptyState, {
      props: { icon: 'branch', line: 'Build a stack', detail: 'Start with a branch.', layout: 'stage', heading: true },
    })
    expect(wrapper.get('.gc-empty-state-copy h2').text()).toBe('Build a stack')
    expect(wrapper.get('.gc-empty-state-copy p').text()).toBe('Start with a branch.')
  })
})
