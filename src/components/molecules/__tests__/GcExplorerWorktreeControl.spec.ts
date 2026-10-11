import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcExplorerWorktreeControl from '@/components/molecules/GcExplorerWorktreeControl.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { EXPLORER_COPY } from '@/constants/explorer'

enableAutoUnmount(afterEach)

describe('worktree status control', () => {
  it('prioritizes the missing state over an unknown dirty count', () => {
    const wrapper = mount(GcExplorerWorktreeControl, {
      props: { path: '/worktree', dirtyCount: null, missing: true },
    })
    expect(wrapper.getComponent(GcStatusPill).props()).toMatchObject({ tone: 'danger', label: EXPLORER_COPY.missing })
    expect(wrapper.get('button').attributes('title')).toBe(`/worktree · ${EXPLORER_COPY.missing}`)
    expect(wrapper.get('button').attributes('aria-label')).toContain(EXPLORER_COPY.missing)
  })

  it('shows the unknown and changed states with an inspect action', async () => {
    const wrapper = mount(GcExplorerWorktreeControl, {
      props: { path: '/worktree', dirtyCount: null },
    })
    expect(wrapper.getComponent(GcStatusPill).props()).toMatchObject({ tone: 'neutral', label: EXPLORER_COPY.statusUnknown })
    await wrapper.setProps({ dirtyCount: 2 })
    expect(wrapper.getComponent(GcStatusPill).props()).toMatchObject({ tone: 'warning', label: EXPLORER_COPY.changed(2) })
    await wrapper.get('button').trigger('click')
    expect(wrapper.emitted('inspect')).toEqual([['/worktree']])
  })
})
