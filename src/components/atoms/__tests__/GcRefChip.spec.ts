import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import { AVATAR_SIZES, REF_ICONS, REF_TONES } from '@/constants/repositoryView'
import type { RefTone } from '@/constants/repositoryView'
import { SECTION_LABEL_CLASSES } from '@/constants/shell'

const TONES = Object.keys(REF_TONES) as RefTone[]
const AVATAR_KEYS = Object.keys(AVATAR_SIZES) as (keyof typeof AVATAR_SIZES)[]

describe('GcRefChip', () => {
  it('gives every ref tone its own palette and icon', () => {
    expect(TONES.length).toBeGreaterThan(0)
    expect(TONES).toEqual(Object.keys(REF_ICONS))
    for (const tone of TONES) {
      const wrapper = mount(GcRefChip, { props: { label: `ref-${tone}`, tone } })
      expect(wrapper.attributes('data-ref-tone')).toBe(tone)
      expect(wrapper.classes()).toEqual(expect.arrayContaining(REF_TONES[tone].split(' ')))
      expect(wrapper.getComponent(GcIcon).props('name')).toBe(REF_ICONS[tone])
      expect(wrapper.text()).toBe(`ref-${tone}`)
    }
  })

  it('renders an untrusted ref name as text rather than markup', () => {
    const label = '<script>unsafe()</script>'
    const wrapper = mount(GcRefChip, { props: { label, tone: 'head' } })
    expect(wrapper.text()).toBe(label)
    expect(wrapper.find('script').exists()).toBe(false)
  })

  it('shows the worktree marker inside the ref pill', () => {
    const wrapper = mount(GcRefChip, { props: { label: 'topic', tone: 'head', worktreeTitle: '/work/topic' } })
    expect(wrapper.get('[data-worktree-marker]').attributes('title')).toBe('/work/topic')
    expect(wrapper.get('[data-worktree-marker]').element.closest('[data-ref-tone]')).toBe(wrapper.element)
  })

  it('lets a shrinking ancestor squeeze the chip instead of clipping it', () => {
    const wrapper = mount(GcRefChip, { props: { label: 'origin/main', tone: 'remote' } })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['w-full', 'min-w-0']))
    expect(wrapper.classes()).not.toContain('shrink-0')
    const label = wrapper.get('span.truncate')
    expect(label.classes()).toEqual(expect.arrayContaining(['min-w-0', 'truncate']))
    expect(label.text()).toBe('origin/main')
  })
})

describe('GcUserAvatar', () => {
  it('defaults to the rail size and exposes the label to assistive technology', () => {
    const wrapper = mount(GcUserAvatar, { props: { initials: 'AL', label: 'Ada Lovelace' } })
    expect(wrapper.attributes('role')).toBe('img')
    expect(wrapper.attributes('aria-label')).toBe('Ada Lovelace')
    expect(wrapper.attributes('title')).toBe('Ada Lovelace')
    expect(wrapper.text()).toBe('AL')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(AVATAR_SIZES.rail.split(' ')))
  })

  it('applies every declared avatar size', () => {
    expect(AVATAR_KEYS.length).toBeGreaterThan(0)
    for (const size of AVATAR_KEYS) {
      const wrapper = mount(GcUserAvatar, { props: { initials: 'AL', label: 'Ada Lovelace', size } })
      expect(wrapper.classes()).toEqual(expect.arrayContaining(AVATAR_SIZES[size].split(' ')))
    }
  })
})

describe('GcSectionLabel', () => {
  it('renders the label as a styled section heading', () => {
    const wrapper = mount(GcSectionLabel, { props: { label: 'Workspace' } })
    expect(wrapper.element.tagName).toBe('H2')
    expect(wrapper.text()).toBe('Workspace')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(SECTION_LABEL_CLASSES.split(' ')))
  })
})
