import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import GcSettingsSigning from '@/components/organisms/GcSettingsSigning.vue'
import { SIGNING_COPY } from '@/constants/settings'
import { useSigningStore } from '@/stores/signing'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

describe('GcSettingsSigning', () => {
  it('shows global controls and dispatches a format change', async () => {
    invoke.mockResolvedValue({ global: { format: 'openpgp', key: null, commitSign: false, tagSign: false, gpgProgram: null, sshProgram: null }, effective: null })
    const pinia = createPinia()
    const wrapper = mount(GcSettingsSigning, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Global Git signing')
    expect(wrapper.text()).toContain('OpenPGP')
    expect(wrapper.get(`input[aria-label="${SIGNING_COPY.key}"]`).attributes('placeholder')).toBe(SIGNING_COPY.keyPlaceholder)
    expect(wrapper.get(`input[aria-label="${SIGNING_COPY.gpgProgram}"]`).attributes('placeholder')).toBe(SIGNING_COPY.gpgProgramPlaceholder)
    expect(wrapper.get(`input[aria-label="${SIGNING_COPY.sshProgram}"]`).classes()).toContain('gc-settings-input-mono')
    const signing = useSigningStore(pinia)
    const set = vi.spyOn(signing, 'set').mockResolvedValue(true)
    await wrapper.findAll('[role="group"] button').find(option => option.text().includes('SSH'))?.trigger('click')
    expect(set).toHaveBeenCalledWith('gpg.format', 'ssh', null)
  })
})
