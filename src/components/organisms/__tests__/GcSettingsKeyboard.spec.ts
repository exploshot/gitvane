import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'
import GcSettingsKeyboard from '@/components/organisms/GcSettingsKeyboard.vue'
import { KEYBOARD_SHORTCUTS } from '@/constants/keyboardShortcuts'
import { useSettingsStore } from '@/stores/settings'

describe('GcSettingsKeyboard', () => {
  it('renders a recorder for every registered shortcut', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsKeyboard, { global: { plugins: [pinia] } })
    expect(KEYBOARD_SHORTCUTS.length).toBeGreaterThanOrEqual(30)
    expect(wrapper.findAll('.gc-settings-row')).toHaveLength(KEYBOARD_SHORTCUTS.length + 1)
    expect(wrapper.text()).toContain(KEYBOARD_SHORTCUTS[0]!.label)
  })
})
