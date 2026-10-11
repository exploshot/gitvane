import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import GcSettingsWorktrees from '@/components/organisms/GcSettingsWorktrees.vue'
import { WORKTREE_SETTINGS_COPY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'

vi.mock('@/types/generated/bindings', () => ({ commands: { saveAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: null }) } }))

describe('GcSettingsWorktrees', () => {
  it('persists parent, prefix and prune preferences through the settings store', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const parent = vi.spyOn(settings, 'setWorktreeParentTemplate').mockResolvedValue(true)
    const prefix = vi.spyOn(settings, 'setWorktreeBranchPrefix').mockResolvedValue(true)
    const prune = vi.spyOn(settings, 'setWorktreePruneOnOpen').mockResolvedValue(true)
    const wrapper = mount(GcSettingsWorktrees, { global: { plugins: [pinia] } })
    const inputs = wrapper.findAll('input[type="text"]')
    expect(inputs).toHaveLength(2)
    expect(inputs[0]!.attributes('placeholder')).toBe(WORKTREE_SETTINGS_COPY.parentPlaceholder)
    expect(inputs[0]!.classes()).toContain('gc-settings-input-mono')
    expect(inputs[1]!.attributes('placeholder')).toBe(WORKTREE_SETTINGS_COPY.prefixPlaceholder)
    await inputs[0]!.setValue('/tmp/{repo}')
    await inputs[0]!.trigger('blur')
    await inputs[1]!.setValue('task/')
    await inputs[1]!.trigger('blur')
    await wrapper.get('input[role="switch"]').setValue(true)
    expect(parent).toHaveBeenCalledWith('/tmp/{repo}')
    expect(prefix).toHaveBeenCalledWith('task/')
    expect(prune).toHaveBeenCalledWith(true)
  })
})
