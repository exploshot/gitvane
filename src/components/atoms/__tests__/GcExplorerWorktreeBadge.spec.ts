import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { EXPLORER_COPY } from '@/constants/explorer'
import type { IconName } from '@/constants/shell'

const MISSING_ICON_NAME: IconName = 'x'

enableAutoUnmount(afterEach)

describe('worktree badge missing state', () => {
  it('renders the missing copy and takes priority over an unknown dirty count', () => {
    const wrapper = mount(GcExplorerWorktreeBadge, {
      props: { path: '/worktree', dirtyCount: null, missing: true },
    })
    expect(wrapper.get('.compact-status').text()).toBe(EXPLORER_COPY.missing)
    expect(wrapper.get('button').attributes('title')).toBe(`/worktree · ${EXPLORER_COPY.missing}`)
  })
  it('renders the compact missing marker instead of the ellipsis', () => {
    const wrapper = mount(GcExplorerWorktreeBadge, {
      props: { path: '/worktree', dirtyCount: null, missing: true },
    })
    const icons = wrapper.findAllComponents(GcIcon)
    expect(icons.length).toBeGreaterThan(0)
    expect(icons.map(icon => icon.props('name'))).toContain(MISSING_ICON_NAME)
    expect(wrapper.text()).not.toContain(EXPLORER_COPY.statusUnknownMarker)
    expect(wrapper.get('button').attributes('aria-label')).toContain(EXPLORER_COPY.missing)
  })
  it('falls back to status-unavailable copy when not missing', () => {
    const wrapper = mount(GcExplorerWorktreeBadge, {
      props: { path: '/worktree', dirtyCount: null, missing: false },
    })
    expect(wrapper.get('.compact-status').text()).toBe(EXPLORER_COPY.statusUnknown)
  })
})
