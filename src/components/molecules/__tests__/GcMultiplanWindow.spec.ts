import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcMultiplanWindow from '@/components/molecules/GcMultiplanWindow.vue'
import { multiplanAnalysis } from '@/tests/support/multiplanFixtures'

describe('Multiplan build window', () => {
  it('keeps an unsaved draft when a refresh has identical saved window values', async () => {
    const window = multiplanAnalysis().snapshot.buildWindow!
    const wrapper = mount(GcMultiplanWindow, { props: { multiplanId: window.multiplanId, window, pending: false } })
    const time = wrapper.get('input[type="time"]')
    await time.setValue('22:15')
    await wrapper.setProps({ window: { ...window, days: [...window.days] } })
    expect((time.element as HTMLInputElement).value).toBe('22:15')
    await wrapper.get('form').trigger('submit')
    const saves = wrapper.emitted('save')!
    expect(saves.length).toBeGreaterThan(0)
    expect(saves[0]).toEqual([{ ...window, localStart: '22:15' }])
  })

  it('resets drafts for a different multiplan and keeps new windows disabled', async () => {
    const window = multiplanAnalysis().snapshot.buildWindow!
    const wrapper = mount(GcMultiplanWindow, { props: { multiplanId: window.multiplanId, window, pending: false } })
    await wrapper.get('input[type="time"]').setValue('22:15')
    await wrapper.setProps({ multiplanId: 'multiplan-2', window: null })
    await wrapper.get('form').trigger('submit')
    const saves = wrapper.emitted('save')!
    expect(saves.length).toBeGreaterThan(0)
    expect(saves[0]?.[0]).toMatchObject({ multiplanId: 'multiplan-2', enabled: false, localStart: '23:00', days: [0, 1, 2, 3, 4, 5, 6] })
  })
})
