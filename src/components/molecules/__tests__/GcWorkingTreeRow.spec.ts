import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { REPOSITORY_STATUS_COPY, STATUS_CODE_LETTERS, STATUS_CODE_TONES } from '@/constants/repositoryStatus'
import {
  WORKING_TREE_COLUMN_TRACKS, WORKING_TREE_COPY, WORKING_TREE_GRID_TEMPLATE, WORKING_TREE_GROUP_LANES,
  WORKING_TREE_GROUP_TONES, WORKING_TREE_ROW_TEMPLATE, WORKING_TREE_SELECT_TEMPLATE,
} from '@/constants/workingTree'
import type { StatusEntry } from '@/types/generated/bindings'

const entry: StatusEntry = { path: 'src/app.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'modified' }

function mountRow(selected: boolean, interactive = true) {
  return mount(GcWorkingTreeRow, {
    props: { group: 'staged' as const, entry, status: 'added' as const, label: entry.path, selected, interactive },
    slots: { actions: '<button data-row-action>Stage</button>' },
  })
}

describe('GcWorkingTreeRow', () => {
  it('announces the selected file only on an interactive row body', async () => {
    const wrapper = mountRow(true)
    expect(wrapper.get('button').attributes('aria-current')).toBe('true')
    expect(wrapper.get('button').attributes('aria-label')).toBe(WORKING_TREE_COPY.inspect(entry.path))
    await wrapper.setProps({ selected: false })
    expect(wrapper.get('button').attributes('aria-current')).toBeUndefined()
    await wrapper.setProps({ selected: true, interactive: false })
    expect(wrapper.find('[aria-current]').exists()).toBe(false)
  })

  it('matches the History row height and column discipline', () => {
    const wrapper = mountRow(false)
    expect(wrapper.element.tagName).toBe('LI')
    expect(wrapper.attributes('style')).toContain(`height: ${COMMIT_ROW_HEIGHT_PX}px`)
    expect(WORKING_TREE_ROW_TEMPLATE).toBe(`${WORKING_TREE_COLUMN_TRACKS.path} ${WORKING_TREE_COLUMN_TRACKS.action}`)
    expect(`${WORKING_TREE_SELECT_TEMPLATE} ${WORKING_TREE_COLUMN_TRACKS.action}`).toBe(WORKING_TREE_GRID_TEMPLATE)
    expect(wrapper.attributes('data-working-tree-row')).toBe(entry.path)
    expect(wrapper.attributes('data-status-group')).toBe('staged')
  })

  it('marks the group as a lane and the status as a code', () => {
    const wrapper = mountRow(false)
    const lanes = wrapper.findAll(`.${WORKING_TREE_GROUP_LANES.staged}`)
    expect(lanes).toHaveLength(1)
    expect(lanes[0].attributes('aria-hidden')).toBe('true')
    const labels = wrapper.findAll(`[data-status-group-label].${WORKING_TREE_GROUP_TONES.staged}`)
    expect(labels).toHaveLength(1)
    expect(labels[0].text()).toBe(REPOSITORY_STATUS_COPY.groups.staged)
    const code = wrapper.get('[data-status-code]')
    expect(code.text()).toBe(STATUS_CODE_LETTERS.added)
    expect(code.attributes('data-status')).toBe('added')
    expect(code.attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.statuses.added)
    expect(code.classes()).toContain(STATUS_CODE_TONES.added)
    expect(code.attributes('data-status-group-label')).toBeUndefined()
  })

  it('keeps the action mounted and reveals it on hover or selection', () => {
    const idle = mountRow(false)
    const idleActions = idle.findAll('[data-row-action]')
    expect(idleActions).toHaveLength(1)
    const idleCell = idle.get('[data-row-action]').element.parentElement
    expect(idleCell?.className).toContain('opacity-0')
    expect(idleCell?.className).toContain('group-hover:opacity-100')
    expect(idleCell?.className).toContain('focus-within:opacity-100')

    const selected = mountRow(true)
    expect(selected.findAll('[data-row-action]')).toHaveLength(1)
    expect(selected.get('[data-row-action]').element.parentElement?.className).toContain('opacity-100')
    expect(selected.attributes('data-selected')).toBe('true')
    expect(selected.classes()).toContain('bg-acbg')
  })

  it('emits select once from the row body without nesting the action button', async () => {
    const wrapper = mountRow(false)
    const buttons = wrapper.findAll('button')
    expect(buttons).toHaveLength(2)
    expect(buttons[0].attributes('aria-label')).toBe(WORKING_TREE_COPY.inspect(entry.path))
    expect(buttons[0].find('button').exists()).toBe(false)
    await buttons[0].trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
    expect(wrapper.element.firstElementChild?.tagName).toBe('BUTTON')
  })

  it('drops the body button and its announced action when not interactive', () => {
    const wrapper = mountRow(false, false)
    const body = wrapper.element.firstElementChild
    expect(body?.tagName).toBe('DIV')
    expect(body?.getAttribute('aria-label')).toBeNull()
    expect(body?.getAttribute('title')).toBe(entry.path)
    expect(wrapper.html()).not.toContain(WORKING_TREE_COPY.inspect(entry.path))
    const buttons = wrapper.findAll('button')
    expect(buttons).toHaveLength(1)
    expect(buttons[0].attributes('data-row-action')).toBeDefined()
    expect(wrapper.get('[data-status-code]').text()).toBe(STATUS_CODE_LETTERS.added)
  })
})
