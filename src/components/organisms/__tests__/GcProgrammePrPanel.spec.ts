import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import type { ProgrammeQuestionDraft } from '@/api/programme'
import GcProgrammePrPanel from '@/components/organisms/GcProgrammePrPanel.vue'
import { PROGRAMME_PRESENTATION_COPY as copy } from '@/constants/programmePresentation'
import { PROGRAMME_REPOSITORY_COPY } from '@/constants/programmeRepository'
import { programmeAnalysis, programmePr, programmeQuestion } from '@/tests/support/programmeFixtures'
import type { ProgrammeSnapshot } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const openRepositoryMock = vi.hoisted(() => vi.fn())
vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: openRepositoryMock, opening: ref(false) }) }),
}))

function mountPanel(snapshot: ProgrammeSnapshot = programmeAnalysis().snapshot) {
  expect(snapshot.prs.length).toBeGreaterThan(0)
  return mount(GcProgrammePrPanel, {
    attachTo: document.body,
    global: { plugins: [createPinia()] },
    props: { pr: snapshot.prs[0]!, snapshot, previousKey: 'CORE-0', nextKey: 'CORE-2', pending: false },
  })
}

function answeredSnapshot(): ProgrammeSnapshot {
  const snapshot = programmeAnalysis().snapshot
  snapshot.questions[0]!.state = 'answered'
  snapshot.decisions = [{ questionId: 'question-1', optionId: 'option-2', note: 'Include migration', answeredBy: 'reviewer', answeredAtMs: 2, questionContentHash: snapshot.questions[0]!.contentHash }]
  return snapshot
}

describe('GcProgrammePrPanel', () => {
  it('opens without marking read and retains step and verification evidence', async () => {
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.emitted('mark-read')).toBeUndefined()
    const steps = wrapper.findAll('[data-ui="programme.step"]')
    const checks = wrapper.findAll('[data-ui="programme.verify-check"]')
    expect(steps).toHaveLength(1)
    expect(checks).toHaveLength(1)
    expect(steps[0]!.text()).toContain('contract.rs:12')
    expect(checks[0]!.text()).toContain('contract_roundtrip')
    expect(checks[0]!.text()).toContain('unit')
    await wrapper.get('[data-ui="programme.mark-read"]').trigger('click')
    expect(wrapper.emitted('mark-read')).toHaveLength(1)
  })

  it('requires a deliberate answer and never renders recommendation prose', async () => {
    const wrapper = mountPanel()
    const options = wrapper.findAll<HTMLInputElement>('input[type="radio"]')
    expect(options).toHaveLength(2)
    expect(options.every(option => !option.element.checked)).toBe(true)
    expect(wrapper.get('[data-ui="programme.question-answer"]').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).not.toContain('This prose must remain hidden')
    await options[1]!.setValue(true)
    await wrapper.get('textarea').setValue('Include migration')
    await wrapper.get('[data-ui="programme.question-answer"]').trigger('click')
    expect(wrapper.emitted('answer')).toEqual([['question-1', 'option-2', 'Include migration']])
  })

  it('requires confirmation of the exact hash and current decisions before approval', async () => {
    const snapshot = answeredSnapshot()
    const wrapper = mountPanel(snapshot)
    await wrapper.get('[data-ui="programme.approve"]').trigger('click')
    expect(wrapper.emitted('approve')).toBeUndefined()
    expect(wrapper.get('[data-ui="programme.approval-hash"]').text()).toBe(snapshot.prs[0]!.contentHash)
    const decisions = wrapper.findAll('[data-ui="programme.approval-decision"]')
    expect(decisions).toHaveLength(1)
    expect(decisions[0]!.text()).toContain('All repositories')
    expect(decisions[0]!.text()).toContain('Include migration')
    await wrapper.get('[data-ui="programme.approval.confirm"]').trigger('click')
    expect(wrapper.emitted('approve')).toHaveLength(1)
  })

  it('creates a manual question with explicit options and recommendation and retains refused drafts', async () => {
    const wrapper = mountPanel()
    await wrapper.get('[data-ui="programme.ask-question"]').trigger('click')
    await wrapper.get('[data-ui="programme.question-prompt"]').setValue(' Which scope? ')
    const options = wrapper.findAll('[data-ui="programme.question-option"]')
    expect(options).toHaveLength(2)
    await options[0]!.setValue(' Core ')
    await options[1]!.setValue('All')
    await wrapper.get('[data-ui="programme.question-recommendation"]').setValue('1')
    await wrapper.get('[data-ui="programme.question-recommendation-note"]').setValue('Include the migration')
    await wrapper.get('[data-ui="programme.question-required"]').setValue(false)
    await wrapper.get('[data-ui="programme.question-form"]').trigger('submit')
    const asks = wrapper.emitted<[ProgrammeQuestionDraft, (saved: boolean) => void]>('ask')!
    expect(asks).toHaveLength(1)
    expect(asks[0]![0]).toEqual({ prompt: 'Which scope?', options: ['Core', 'All'], recommendedOptionIndex: 1,
      recommendationNote: 'Include the migration', required: false })
    asks[0]![1](false)
    await flushPromises()
    expect(wrapper.get<HTMLInputElement>('[data-ui="programme.question-prompt"]').element.value).toBe(' Which scope? ')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    await wrapper.get('[data-ui="programme.question-form"]').trigger('submit')
    expect(asks).toHaveLength(2)
    asks[1]![1](true)
    await flushPromises()
    expect(wrapper.find('[data-ui="programme.question-form"]').exists()).toBe(false)
  })

  it('discards an unsent question draft when navigating to another PR', async () => {
    const snapshot = programmeAnalysis().snapshot
    snapshot.prs.push(programmePr({ id: 'pr-2', key: 'CORE-2' }))
    const wrapper = mountPanel(snapshot)
    await wrapper.get('[data-ui="programme.ask-question"]').trigger('click')
    await wrapper.get('[data-ui="programme.question-prompt"]').setValue('Draft for first PR')
    expect(snapshot.prs).toHaveLength(2)
    await wrapper.setProps({ pr: snapshot.prs[1]! })
    expect(wrapper.find('[data-ui="programme.question-form"]').exists()).toBe(false)
    await wrapper.get('[data-ui="programme.ask-question"]').trigger('click')
    expect(wrapper.get<HTMLInputElement>('[data-ui="programme.question-prompt"]').element.value).toBe('')
    expect(wrapper.emitted('ask')).toBeUndefined()
  })

  it.each(['accept', 'dismiss'] as const)('offers an explicit %s action for a suggested agent question', async resolution => {
    const snapshot = programmeAnalysis().snapshot
    snapshot.questions = [programmeQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    const wrapper = mountPanel(snapshot)
    const questions = wrapper.findAll('[data-ui="programme.question"]')
    expect(questions).toHaveLength(1)
    expect(questions[0]!.attributes('disabled')).toBeUndefined()
    expect(wrapper.find('[data-ui="programme.question-answer"]').exists()).toBe(false)
    expect(wrapper.get('input[type="radio"]').attributes('disabled')).toBeDefined()
    await wrapper.get(`[data-ui="programme.suggestion-${resolution}"]`).trigger('click')
    expect(wrapper.emitted('resolve-suggestion')).toEqual([['question-1', resolution]])
    expect(wrapper.emitted('answer')).toBeUndefined()
    const updated = structuredClone(snapshot)
    updated.questions[0]!.state = resolution === 'accept' ? 'open' : 'withdrawn'
    await wrapper.setProps({ snapshot: updated })
    expect(wrapper.find('[data-ui="programme.suggestion-accept"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="programme.question-answer"]').exists()).toBe(resolution === 'accept')
    expect(wrapper.findAll('[data-ui="programme.question"]')).toHaveLength(resolution === 'accept' ? 1 : 0)
  })

  it.each(['pending', 'unavailable'] as const)('disables question creation and suggestion decisions when %s', async state => {
    const snapshot = programmeAnalysis().snapshot
    snapshot.questions = [programmeQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    if (state === 'unavailable') snapshot.prs[0]!.repositoryState = { kind: 'unavailable', reason: 'missing' }
    const wrapper = mountPanel(snapshot)
    if (state === 'pending') await wrapper.setProps({ pending: true })
    const controls = [wrapper.get('[data-ui="programme.ask-question"]'), wrapper.get('[data-ui="programme.suggestion-accept"]'),
      wrapper.get('[data-ui="programme.suggestion-dismiss"]')]
    expect(wrapper.findAll('[data-ui="programme.question"]')).toHaveLength(1)
    for (const control of controls) {
      expect(control.attributes('disabled')).toBeDefined()
      await control.trigger('click')
    }
    expect(wrapper.find('[data-ui="programme.question-form"]').exists()).toBe(false)
    expect(wrapper.emitted('ask')).toBeUndefined()
    expect(wrapper.emitted('resolve-suggestion')).toBeUndefined()
  })

  it('retains an unanswered draft when a refresh keeps the same question', async () => {
    const snapshot = programmeAnalysis().snapshot
    const wrapper = mountPanel(snapshot)
    await wrapper.get('input[value="option-2"]').setValue(true)
    await wrapper.get('textarea').setValue('Keep this draft')
    const refreshed = structuredClone(snapshot)
    refreshed.programme.revision += 1
    await wrapper.setProps({ snapshot: refreshed, pr: refreshed.prs[0]! })
    expect(wrapper.get<HTMLInputElement>('input[value="option-2"]').element.checked).toBe(true)
    expect(wrapper.get<HTMLTextAreaElement>('textarea').element.value).toBe('Keep this draft')
    await wrapper.get('[data-ui="programme.question-answer"]').trigger('click')
    expect(wrapper.emitted('answer')).toEqual([['question-1', 'option-2', 'Keep this draft']])
  })

  it('cancels approval confirmation when the viewed revision changes', async () => {
    const snapshot = answeredSnapshot()
    const wrapper = mountPanel(snapshot)
    await wrapper.get('[data-ui="programme.approve"]').trigger('click')
    expect(wrapper.find('[data-ui="programme.approval-summary"]').exists()).toBe(true)
    const next = structuredClone(snapshot)
    next.programme.revision += 1
    next.prs[0]!.contentHash = 'd'.repeat(64)
    await wrapper.setProps({ snapshot: next, pr: next.prs[0]! })
    expect(wrapper.find('[data-ui="programme.approval-summary"]').exists()).toBe(false)
    expect(wrapper.emitted('approve')).toBeUndefined()
  })

  it('blocks approval while a required answer is stale', () => {
    const snapshot = answeredSnapshot()
    snapshot.questions[0]!.contentHash = 'new-question-hash'
    const wrapper = mountPanel(snapshot)
    expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-ui="programme.approval-summary"]').exists()).toBe(false)
  })

  it('navigates by keyboard without taking arrow keys from decision fields', async () => {
    const wrapper = mountPanel()
    await wrapper.trigger('keydown', { key: 'ArrowLeft' })
    await wrapper.trigger('keydown', { key: 'ArrowRight' })
    expect(wrapper.emitted('previous')).toHaveLength(1)
    expect(wrapper.emitted('next')).toHaveLength(1)
    await wrapper.get('textarea').trigger('keydown', { key: 'ArrowRight' })
    await wrapper.get('input[type="radio"]').trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('previous')).toHaveLength(1)
    expect(wrapper.emitted('next')).toHaveLength(1)
    await wrapper.setProps({ previousKey: null, nextKey: null })
    await wrapper.trigger('keydown', { key: 'ArrowLeft' })
    await wrapper.trigger('keydown', { key: 'ArrowRight' })
    expect(wrapper.emitted('previous')).toHaveLength(1)
    expect(wrapper.emitted('next')).toHaveLength(1)
    await wrapper.trigger('keydown', { key: 'Escape' })
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('traps focus and restores the opener on unmount', async () => {
    const opener = document.createElement('button')
    document.body.append(opener)
    opener.focus()
    const wrapper = mountPanel(answeredSnapshot())
    await wrapper.setProps({ modal: true })
    await flushPromises()
    const close = wrapper.get('[data-ui="programme.panel-close"]')
    expect(document.activeElement).toBe(close.element)
    await close.trigger('keydown', { key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(wrapper.get('[data-ui="programme.approve"]').element)
    await wrapper.get('[data-ui="programme.approve"]').trigger('keydown', { key: 'Tab' })
    expect(document.activeElement).toBe(close.element)
    wrapper.unmount()
    expect(document.activeElement).toBe(opener)
    opener.remove()
  })

  it('does not trap Tab in the nonmodal desktop panel', async () => {
    const wrapper = mountPanel(answeredSnapshot())
    await flushPromises()
    expect(wrapper.attributes('aria-modal')).toBeUndefined()
    const last = wrapper.get<HTMLButtonElement>('[data-ui="programme.approve"]').element
    last.focus()
    const event = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    last.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(false)
  })

  it('preserves an unavailable repository PR and permits reading its saved snapshot', async () => {
    const snapshot = answeredSnapshot()
    snapshot.prs[0]!.repositoryState = { kind: 'unavailable', reason: 'missing' }
    const wrapper = mountPanel(snapshot)
    expect(wrapper.text()).toContain('Core contract')
    expect(wrapper.text()).not.toContain(snapshot.prs[0]!.repositoryId)
    expect(wrapper.get('[data-ui="programme.repository-unavailable"]').text()).toBe(PROGRAMME_REPOSITORY_COPY.missing)
    expect(wrapper.get('[data-ui="programme.repository-action"]').text()).toBe(PROGRAMME_REPOSITORY_COPY.open)
    expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="programme.mark-read"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="programme.mark-read"]').trigger('click')
    expect(wrapper.emitted('mark-read')).toHaveLength(1)
  })

  it('blocks approval when the backend board reports ineligibility', async () => {
    const wrapper = mountPanel(answeredSnapshot())
    await wrapper.setProps({ approvalEligible: false })
    expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="programme.approve"]').trigger('click')
    expect(wrapper.find('[data-ui="programme.approval-summary"]').exists()).toBe(false)
    expect(wrapper.emitted('approve')).toBeUndefined()
  })
})
