import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcShortcutRecorder from '@/components/molecules/GcShortcutRecorder.vue'
import { isMacOsPlatform } from '@/composables/usePlatform'

describe('GcShortcutRecorder', () => {
  it('records a chord and emits reset', async () => {
    const wrapper = mount(GcShortcutRecorder, { props: { tokens: ['⌘', 'F'], changed: true } })
    const buttons = wrapper.findAll('button')
    await buttons[0]!.trigger('click')
    await buttons[0]!.trigger('keydown', { key: 'y', code: 'KeyY', metaKey: isMacOsPlatform(), ctrlKey: !isMacOsPlatform() })
    expect(wrapper.emitted('record')?.[0]).toEqual(['Mod+KeyY'])
    await buttons[1]!.trigger('click')
    expect(wrapper.emitted('reset')).toHaveLength(1)
  })
})
