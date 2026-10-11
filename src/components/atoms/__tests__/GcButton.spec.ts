import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcButton from '@/components/atoms/GcButton.vue'

describe('GcButton', () => {
  it.each([
    ['dangerGhost', 'text-red'],
    ['toolbar', 'hover:bg-elev2'],
    ['icon', 'hover:bg-elev'],
    ['successOutline', 'text-green'],
    ['dangerOutline', 'disabled:border-bd'],
    ['accent', 'text-ac'],
    ['link', 'underline'],
    ['mutedIcon', 'text-tx3'],
    ['surface', 'bg-panel'],
    ['muted', 'hover:text-tx'],
    ['subtle', 'hover:bg-acbg'],
    ['quiet', 'text-inherit'],
    ['repository', 'hover:text-ac2'],
    ['roundSurface', 'border-bd2'],
    ['raised', 'bg-elev2'],
    ['outlineHover', 'hover:border-ac'],
    ['outlineAccent', 'text-ac2'],
    ['iconSoft', 'hover:bg-elev2'],
    ['softLink', 'underline'],
    ['trigger', 'hover:text-tx'],
    ['accentSoft', 'text-ac2'],
  ] as const)('applies the %s variant', (variant, expectedClass) => {
    const button = mount(GcButton, { props: { variant } }).get('button')
    expect(button.classes()).toContain(expectedClass)
  })

  it('applies compact sizing and native disabled behavior', () => {
    const button = mount(GcButton, { props: { size: 'compact', disabled: true } }).get('button')
    expect(button.classes()).toContain('min-h-gc-30')
    expect(button.attributes('disabled')).toBeDefined()
  })

  it('mutes only disabled danger buttons', async () => {
    const wrapper = mount(GcButton, { props: { variant: 'danger', disabled: true } })
    const button = wrapper.get('button')
    expect(button.classes()).toContain('border-bd')
    expect(button.classes()).toContain('text-tx2')
    expect(button.classes()).not.toContain('border-red')
    await wrapper.setProps({ disabled: false })
    expect(button.classes()).toContain('border-red')
    expect(button.classes()).toContain('text-red')
  })

  it('keeps row targets free of button styling when unstyled', () => {
    const button = mount(GcButton, { props: { unstyled: true, variant: 'dangerGhost', size: 'compact' } }).get('button')
    expect(button.classes()).not.toContain('text-red')
    expect(button.classes()).not.toContain('min-h-gc-30')
    expect(button.classes()).toContain('focus-visible:outline')
  })

  it('aligns menu actions without competing justification classes', () => {
    const button = mount(GcButton, { props: { align: 'start' } }).get('button')
    expect(button.classes()).toContain('justify-start')
    expect(button.classes()).not.toContain('justify-center')
  })
})
