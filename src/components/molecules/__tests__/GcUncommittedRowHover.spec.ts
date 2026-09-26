import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { COMMIT_GRAPH_LANE_COLORS } from '@/constants/graph'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'

describe('worktree inline action', () => {
  it('opens another worktree without selecting its inspection row and keeps explicit conflict counts', async () => {
    const wrapper = mount(GcUncommittedRow, { props: { path: '/workspace/linked', selected: false, changeCount: 4, counts: { modified: 1, added: 1, deleted: 1, conflicted: 1 } } })
    expect(wrapper.get('[data-worktree-counts]').text()).toContain('! 1')
    expect(wrapper.get('[title="linked"]').text()).toBe('linked')
    expect(wrapper.text()).not.toContain('/workspace/linked')
    await wrapper.get('[data-open-worktree]').trigger('click')
    expect(wrapper.emitted('open')).toHaveLength(1)
    expect(wrapper.emitted('select')).toBeUndefined()
    await wrapper.get('[data-uncommitted-row]').trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
    await wrapper.setProps({ current: true })
    expect(wrapper.find('[data-open-worktree]').exists()).toBe(false)
  })
})

it('uses the canvas lane palette for WIP hover tint without changing row height', async () => {
  const wrapper = mount(GcUncommittedRow, { props: { selected: false, changeCount: 1, lane: 2, highlighted: true } })
  const row = wrapper.get<HTMLElement>('[data-uncommitted-row]')
  const height = row.element.style.height
  expect(row.element.style.getPropertyValue('--wip-lane-color')).toBe(COMMIT_GRAPH_LANE_COLORS[2])
  expect(row.element.style.backgroundColor).toContain('color-mix')
  await wrapper.setProps({ highlighted: false })
  expect(row.element.style.backgroundColor).toBe('')
  expect(row.element.style.height).toBe(height)
})
