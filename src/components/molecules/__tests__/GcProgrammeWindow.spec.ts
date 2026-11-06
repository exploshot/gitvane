import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcProgrammeWindow from '@/components/molecules/GcProgrammeWindow.vue'
import { programmeAnalysis } from '@/tests/support/programmeFixtures'

describe('Programme build window', () => {
  it('keeps an unsaved draft when a refresh has identical saved window values', async () => {
    const window = programmeAnalysis().snapshot.buildWindow!
    const wrapper = mount(GcProgrammeWindow, { props: { programmeId: window.programmeId, window, pending: false } })
    const time = wrapper.get('input[type="time"]')
    await time.setValue('22:15')
    await wrapper.setProps({ window: { ...window, days: [...window.days] } })
    expect((time.element as HTMLInputElement).value).toBe('22:15')
    await wrapper.get('form').trigger('submit')
    const saves = wrapper.emitted('save')!
    expect(saves.length).toBeGreaterThan(0)
    expect(saves[0]).toEqual([{ ...window, localStart: '22:15' }])
  })

  it('resets drafts for a different programme and keeps new windows disabled', async () => {
    const window = programmeAnalysis().snapshot.buildWindow!
    const wrapper = mount(GcProgrammeWindow, { props: { programmeId: window.programmeId, window, pending: false } })
    await wrapper.get('input[type="time"]').setValue('22:15')
    await wrapper.setProps({ programmeId: 'programme-2', window: null })
    await wrapper.get('form').trigger('submit')
    const saves = wrapper.emitted('save')!
    expect(saves.length).toBeGreaterThan(0)
    expect(saves[0]?.[0]).toMatchObject({ programmeId: 'programme-2', enabled: false, localStart: '23:00', days: [0, 1, 2, 3, 4, 5, 6] })
  })
})
