import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import GcProgrammeQuestionForm from '@/components/molecules/GcProgrammeQuestionForm.vue'
import { PROGRAMME_QUESTION_MAX_OPTIONS, PROGRAMME_QUESTION_MAX_OPTION_BYTES, PROGRAMME_QUESTION_MAX_NOTE_BYTES } from '@/constants/programmeQuestions'

enableAutoUnmount(afterEach)

async function openForm() {
  const wrapper = mount(GcProgrammeQuestionForm, { props: { disabled: false } })
  await wrapper.get('[data-ui="programme.ask-question"]').trigger('click')
  await wrapper.get('[data-ui="programme.question-prompt"]').setValue('Choose scope')
  const options = wrapper.findAll('[data-ui="programme.question-option"]')
  expect(options).toHaveLength(2)
  await options[0]!.setValue('Core')
  await options[1]!.setValue('All')
  return wrapper
}

describe('GcProgrammeQuestionForm', () => {
  it('keeps recommendations optional and does not invent a selected choice', async () => {
    const wrapper = await openForm()
    expect(wrapper.get<HTMLSelectElement>('[data-ui="programme.question-recommendation"]').element.value).toBe('')
    expect(wrapper.get('[data-ui="programme.question-recommendation-note"]').attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('ask')).toHaveLength(1)
    expect(wrapper.emitted('ask')![0]![0]).toEqual({ prompt: 'Choose scope', options: ['Core', 'All'],
      recommendedOptionIndex: null, recommendationNote: null, required: true })
  })

  it.each([
    { name: 'blank', value: '' },
    { name: 'duplicate', value: ' Core ' },
    { name: 'control-character', value: 'A\tB' },
    { name: 'oversized UTF-8', value: 'é'.repeat(PROGRAMME_QUESTION_MAX_OPTION_BYTES) },
  ])('refuses a $name option without emitting a question', async ({ value }) => {
    const wrapper = await openForm()
    const options = wrapper.findAll('[data-ui="programme.question-option"]')
    expect(options).toHaveLength(2)
    await options[1]!.setValue(value)
    expect(wrapper.get('[data-ui="programme.question-submit"]').attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('ask')).toBeUndefined()
  })

  it('bounds option controls and clears the recommendation when removing an option', async () => {
    const wrapper = await openForm()
    for (let count = wrapper.findAll('[data-ui="programme.question-option"]').length; count < PROGRAMME_QUESTION_MAX_OPTIONS; count++) {
      await wrapper.get('[data-ui="programme.question-add-option"]').trigger('click')
    }
    const options = wrapper.findAll('[data-ui="programme.question-option"]')
    expect(options.length).toBeGreaterThan(2)
    expect(options).toHaveLength(PROGRAMME_QUESTION_MAX_OPTIONS)
    expect(wrapper.get('[data-ui="programme.question-add-option"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="programme.question-recommendation"]').setValue('1')
    await wrapper.get('[data-ui="programme.question-recommendation-note"]').setValue('Keep context')
    await wrapper.get('[data-ui="programme.question-remove-option"]').trigger('click')
    expect(wrapper.get<HTMLSelectElement>('[data-ui="programme.question-recommendation"]').element.value).toBe('')
    expect(wrapper.get<HTMLTextAreaElement>('[data-ui="programme.question-recommendation-note"]').element.value).toBe('')
    expect(wrapper.findAll('[data-ui="programme.question-option"]')).toHaveLength(PROGRAMME_QUESTION_MAX_OPTIONS - 1)
  })

  it('preserves the draft while pending and blocks direct duplicate submission', async () => {
    const wrapper = await openForm()
    await wrapper.setProps({ disabled: true })
    expect(wrapper.get('[data-ui="programme.question-submit"]').attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('ask')).toBeUndefined()
    expect(wrapper.get<HTMLInputElement>('[data-ui="programme.question-prompt"]').element.value).toBe('Choose scope')
    await wrapper.setProps({ disabled: false })
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('ask')).toHaveLength(1)
  })

  it('allows removing a recommendation whose note exceeds the UTF-8 limit', async () => {
    const wrapper = await openForm()
    await wrapper.get('[data-ui="programme.question-recommendation"]').setValue('1')
    await wrapper.get('[data-ui="programme.question-recommendation-note"]').setValue('é'.repeat(PROGRAMME_QUESTION_MAX_NOTE_BYTES))
    expect(wrapper.get('[data-ui="programme.question-submit"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="programme.question-recommendation"]').setValue('')
    expect(wrapper.get('[data-ui="programme.question-submit"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('ask')).toHaveLength(1)
    expect(wrapper.emitted('ask')![0]![0]).toMatchObject({ recommendedOptionIndex: null, recommendationNote: null })
  })
})
