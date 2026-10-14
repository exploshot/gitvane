import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { SECTION_LABEL_CLASSES } from '@/constants/shell'

describe('GcSectionHeader', () => {
  it('uses the panel title token', () => {
    const wrapper = mount(GcSectionHeader, { props: { title: 'Recent repositories', variant: 'panel' } })
    expect(wrapper.get('h2').classes()).toEqual(expect.arrayContaining(['text-gc-13', 'font-semibold', 'text-tx']))
    expect(wrapper.text()).toBe('Recent repositories')
  })

  it('allows long panel titles to wrap', () => {
    const wrapper = mount(GcSectionHeader, { props: { title: 'Review the pull request in dependency order', variant: 'panel', wrapTitle: true } })
    const titles = wrapper.findAll('h2 span')
    expect(titles.length).toBeGreaterThan(0)
    expect(titles).toHaveLength(1)
    expect(titles[0]!.classes()).toContain('whitespace-normal')
    expect(titles[0]!.classes()).toContain('break-words')
    expect(titles[0]!.classes()).not.toContain('truncate')
  })

  it('uses the eyebrow token and shared count chip', () => {
    const wrapper = mount(GcSectionHeader, { props: { title: 'Stacks', variant: 'eyebrow', count: 0 } })
    expect(wrapper.get('h2').classes()).toEqual(expect.arrayContaining(SECTION_LABEL_CLASSES.split(' ')))
    expect(wrapper.get('[data-section-count]').text()).toBe('0')
    expect(wrapper.get('[data-section-count]').attributes('data-count-badge')).toBe('')
    expect(wrapper.get('[data-section-count]').classes()).toContain('text-tx3')
  })

  it('places actions on the right', () => {
    const wrapper = mount(GcSectionHeader, {
      props: { title: 'Stack overview', variant: 'eyebrow' },
      slots: { actions: '<button>main</button>' },
    })
    expect(wrapper.find('[data-section-count]').exists()).toBe(false)
    expect(wrapper.get('button').text()).toBe('main')
    expect(wrapper.get('button').element.parentElement?.classList.contains('ml-auto')).toBe(true)
  })

  it('renders a leading icon beside the title', () => {
    const wrapper = mount(GcSectionHeader, { props: { title: 'Pull requests', variant: 'panel', icon: 'pullRequests' } })
    expect(wrapper.find('svg').exists()).toBe(true)
    expect(wrapper.get('h2').text()).toBe('Pull requests')
  })

  it('exposes collapse state and emits a toggle', async () => {
    const wrapper = mount(GcSectionHeader, {
      props: { title: 'Local', variant: 'eyebrow', collapsible: true, expanded: false, count: 3 },
    })
    expect(wrapper.get('button').attributes('aria-expanded')).toBe('false')
    expect(wrapper.get('[data-section-count]').text()).toBe('3')
    await wrapper.get('button').trigger('click')
    expect(wrapper.emitted('toggle')).toHaveLength(1)
  })
})
