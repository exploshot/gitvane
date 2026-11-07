import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcProfileWriterBadge from '@/components/molecules/GcProfileWriterBadge.vue'
import { PROFILE_WRITER_COPY } from '@/constants/profileWriter'
import type { ProfileWriterState } from '@/types/generated/bindings'

const STATES: ProfileWriterState[] = [
  { kind: 'alone' },
  { kind: 'daemonPeer' },
  { kind: 'unknown', cause: 'untrustedRuntime' },
  { kind: 'unknown', cause: 'discoveryOverflow' },
  { kind: 'unknown', cause: 'runtimeUnreadable' },
  { kind: 'unknown', cause: 'socketUnreadable' },
  { kind: 'unknown', cause: 'probeTimedOut' },
]

describe('GcProfileWriterBadge', () => {
  it.each(STATES)('labels and explains %o', state => {
    const badge = mount(GcProfileWriterBadge, { props: { state } }).get('[data-ui="profile-writer.badge"]')
    expect(badge.text()).toBe(PROFILE_WRITER_COPY.badgeLabel(state))
    expect(badge.attributes('title')).toBe(PROFILE_WRITER_COPY.badgeTitle(state))
    expect(badge.attributes('data-state')).toBe(state.kind)
  })

  it('gives every state a distinct explanation', () => {
    const titles = new Set(STATES.map(state => PROFILE_WRITER_COPY.badgeTitle(state)))
    expect(STATES).toHaveLength(7)
    expect(titles.size).toBe(STATES.length)
  })
})
