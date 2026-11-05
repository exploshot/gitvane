import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import GcProgrammePrPanel from '@/components/organisms/GcProgrammePrPanel.vue'
import { PROGRAMME_PRESENTATION_COPY as copy } from '@/constants/programmePresentation'
import { programmeAnalysis } from '@/tests/support/programmeFixtures'
import type { ProgrammeSnapshot } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

function mountPanel(snapshot: ProgrammeSnapshot = programmeAnalysis().snapshot) {
  expect(snapshot.prs.length).toBeGreaterThan(0)
  return mount(GcProgrammePrPanel, {
    attachTo: document.body,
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
    expect(wrapper.text()).toContain('repo-1')
    expect(wrapper.get('[data-ui="programme.repository-unavailable"]').text()).toBe(copy.repositoryUnavailable)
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
