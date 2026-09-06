import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcWorkspaceRow from '@/components/molecules/GcWorkspaceRow.vue'
import GcWorkspaceSection from '@/components/molecules/GcWorkspaceSection.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { WORKSPACE_ICON_TONES, WORKSPACE_ROW_STATES } from '@/constants/repositoryView'
import type { WorkspaceRowState, WorkspaceTone } from '@/constants/repositoryView'

const TONES = Object.keys(WORKSPACE_ICON_TONES) as WorkspaceTone[]
const STATES = Object.keys(WORKSPACE_ROW_STATES) as WorkspaceRowState[]
const SLOT = '<span data-trailing>chip</span>'

describe('GcWorkspaceSection', () => {
  it('starts expanded and collapses its rows on toggle', async () => {
    const wrapper = mount(GcWorkspaceSection, {
      props: { label: REPOSITORY_COPY.local, meta: REPOSITORY_COPY.countMeta(2) },
      slots: { default: SLOT },
    })
    const toggle = wrapper.get('button')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(wrapper.findAll('[data-trailing]')).toHaveLength(1)
    expect(wrapper.getComponent(GcIcon).classes()).not.toContain('-rotate-90')

    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('false')
    expect(wrapper.findAll('[data-trailing]')).toHaveLength(0)
    expect(wrapper.getComponent(GcIcon).classes()).toContain('-rotate-90')

    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(wrapper.findAll('[data-trailing]')).toHaveLength(1)
  })

  it('emphasises the meta count only when asked, and omits it when absent', () => {
    const meta = REPOSITORY_COPY.countMeta(3)
    const plain = mount(GcWorkspaceSection, { props: { label: REPOSITORY_COPY.tags, meta } })
    const emphasised = mount(GcWorkspaceSection, { props: { label: REPOSITORY_COPY.worktrees, meta, emphasis: true } })
    const bare = mount(GcWorkspaceSection, { props: { label: REPOSITORY_COPY.stashes } })

    expect(plain.text()).toContain(meta)
    expect(plain.get('span.text-tx3').text()).toBe(meta)
    expect(emphasised.get('span.text-ac2').text()).toBe(meta)
    expect(bare.get('button').text()).toBe(REPOSITORY_COPY.stashes)
  })
})

describe('GcWorkspaceRow', () => {
  it('defaults to the muted, unselected presentation', () => {
    const wrapper = mount(GcWorkspaceRow, { props: { label: 'main', icon: 'branch' } })
    expect(wrapper.attributes('data-row-state')).toBe('default')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(WORKSPACE_ROW_STATES.default.split(' ')))
    expect(wrapper.getComponent(GcIcon).classes()).toContain(WORKSPACE_ICON_TONES.muted)
    expect(wrapper.get('[title="main"]').classes()).not.toContain('font-semibold')
  })

  it('renders every tone and state, and hosts trailing content', () => {
    expect(TONES.length).toBeGreaterThan(0)
    expect(STATES.length).toBeGreaterThan(0)
    for (const tone of TONES) {
      for (const state of STATES) {
        const wrapper = mount(GcWorkspaceRow, {
          props: { label: 'feature', icon: 'worktree', tone, state },
          slots: { default: SLOT },
        })
        expect(wrapper.attributes('data-row-state')).toBe(state)
        expect(wrapper.classes()).toEqual(expect.arrayContaining(WORKSPACE_ROW_STATES[state].split(' ')))
        expect(wrapper.getComponent(GcIcon).classes()).toContain(WORKSPACE_ICON_TONES[tone])
        expect(wrapper.findAll('[data-trailing]')).toHaveLength(1)
      }
    }
  })
})

describe('GcEmptyState', () => {
  it('shows only the line when no detail explains the gap', () => {
    const wrapper = mount(GcEmptyState, { props: { icon: 'stash', line: REPOSITORY_COPY.noStashes } })
    expect(wrapper.findAll('p')).toHaveLength(1)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noStashes)
    expect(wrapper.getComponent(GcIcon).props('name')).toBe('stash')
  })

  it('shows the detail that names the missing core capability', () => {
    const wrapper = mount(GcEmptyState, {
      props: { icon: 'stash', line: REPOSITORY_COPY.noStashes, detail: REPOSITORY_COPY.noStashCommand },
    })
    const paragraphs = wrapper.findAll('p')
    expect(paragraphs).toHaveLength(2)
    expect(paragraphs[1]!.text()).toBe(REPOSITORY_COPY.noStashCommand)
  })
})
