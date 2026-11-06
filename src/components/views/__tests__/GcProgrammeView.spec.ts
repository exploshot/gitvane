import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { PROGRAMME_GUIDE } from '@/constants/programme'
import GcProgrammeView from '@/components/views/GcProgrammeView.vue'
import { useMessagesStore } from '@/stores/messages'
import { useProgrammeStore } from '@/stores/programme'
import { programmeAnalysis, programmeQuestion } from '@/tests/support/programmeFixtures'
import type { ProgrammeAnalysis, ProgrammeQuestionMutation } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  programmeListForRepository: vi.fn(), programmeShow: vi.fn(), programmeNearby: vi.fn(),
  programmeAsk: vi.fn(), programmeResolveSuggestion: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })

function mutation(analysis: ProgrammeAnalysis, questionId: string): ProgrammeQuestionMutation {
  const snapshot = analysis.snapshot
  expect(snapshot.questions.length).toBeGreaterThan(0)
  expect(snapshot.prs.length).toBeGreaterThan(0)
  const question = snapshot.questions.find(item => item.id === questionId)
  expect(question).toBeDefined()
  const pr = snapshot.prs.find(item => item.id === question!.prId)
  expect(pr).toBeDefined()
  return { question: question!, decision: null, revision: snapshot.programme.revision,
    prContentHash: pr!.contentHash, repositoryState: pr!.repositoryState,
    counts: [{ prId: pr!.id, openCount: snapshot.questions.filter(item => item.prId === pr!.id && item.state === 'open').length }] }
}

async function openPanel() {
  const wrapper = mount(GcProgrammeView)
  await flushPromises()
  const rows = wrapper.findAll('[data-ui="programme.board"] [data-ui="programme.pr-row"]')
  expect(rows.length).toBeGreaterThan(0)
  await rows[0]!.get('[data-ui="programme.row-action"]').trigger('click')
  await flushPromises()
  return wrapper
}

async function fillQuestion(wrapper: Awaited<ReturnType<typeof openPanel>>) {
  await wrapper.get('[data-ui="programme.ask-question"]').trigger('click')
  await wrapper.get('[data-ui="programme.question-prompt"]').setValue('Which migration?')
  const options = wrapper.findAll('[data-ui="programme.question-option"]')
  expect(options).toHaveLength(2)
  await options[0]!.setValue('Incremental')
  await options[1]!.setValue('Atomic')
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const fixture = programmeAnalysis()
  mockCommands.programmeListForRepository.mockResolvedValue(ok([fixture.snapshot.programme]))
  mockCommands.programmeShow.mockResolvedValue(ok(fixture))
  mockCommands.programmeNearby.mockResolvedValue(ok([]))
})

describe('GcProgrammeView question controls', () => {
  it('routes manual-question creation from the panel to typed IPC and displays the saved question', async () => {
    const wrapper = await openPanel()
    const saved = useProgrammeStore().analysis!
    const updated = programmeAnalysis()
    const question = programmeQuestion({ id: 'manual-question', source: 'manual', ruleId: null, prompt: 'Which migration?',
      options: [{ id: 'option-1', label: 'Incremental' }, { id: 'option-2', label: 'Atomic' }],
      recommendedOptionId: null, recommendationNote: null })
    updated.snapshot.questions.push(question)
    updated.snapshot.programme.revision++
    mockCommands.programmeAsk.mockResolvedValueOnce(ok(mutation(updated, question.id)))
    mockCommands.programmeShow.mockResolvedValueOnce(ok(updated))
    await fillQuestion(wrapper)
    await wrapper.get('[data-ui="programme.question-form"]').trigger('submit')
    await flushPromises()
    expect(mockCommands.programmeAsk).toHaveBeenCalledOnce()
    expect(mockCommands.programmeAsk).toHaveBeenCalledWith({ programmeId: saved.snapshot.programme.id, prId: question.prId,
      expectedRevision: saved.snapshot.programme.revision, prompt: 'Which migration?', options: ['Incremental', 'Atomic'],
      recommendedOptionIndex: null, recommendationNote: null, required: true })
    const questions = wrapper.findAll('[data-ui="programme.question"]')
    expect(questions).toHaveLength(2)
    expect(questions[1]!.text()).toContain('Which migration?')
    expect(wrapper.find('[data-ui="programme.question-form"]').exists()).toBe(false)
  })

  it('keeps a refused manual draft and reports the IPC failure only through Message centre', async () => {
    const wrapper = await openPanel()
    const saved = useProgrammeStore().analysis
    mockCommands.programmeAsk.mockResolvedValueOnce({ status: 'error', error: { code: 'programme_revision_stale', message: 'Refresh the stale question revision' } })
    await fillQuestion(wrapper)
    await wrapper.get('[data-ui="programme.question-form"]').trigger('submit')
    await flushPromises()
    expect(mockCommands.programmeAsk).toHaveBeenCalledOnce()
    expect(useProgrammeStore().analysis).toBe(saved)
    expect(wrapper.get<HTMLInputElement>('[data-ui="programme.question-prompt"]').element.value).toBe('Which migration?')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toContain('Refresh the stale question revision')
    expect(wrapper.text()).not.toContain('Refresh the stale question revision')
  })

  it.each(['accept', 'dismiss'] as const)('routes a suggestion %s to IPC and displays the backend transition', async resolution => {
    const fixture = programmeAnalysis()
    fixture.snapshot.questions = [programmeQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    mockCommands.programmeShow.mockResolvedValue(ok(fixture))
    const wrapper = await openPanel()
    expect(wrapper.findAll('[data-ui="programme.question"]')).toHaveLength(1)
    const updated = structuredClone(fixture)
    updated.snapshot.programme.revision++
    updated.snapshot.questions[0]!.state = resolution === 'accept' ? 'open' : 'withdrawn'
    const question = fixture.snapshot.questions[0]!
    mockCommands.programmeResolveSuggestion.mockResolvedValueOnce(ok(mutation(updated, question.id)))
    mockCommands.programmeShow.mockResolvedValueOnce(ok(updated))
    await wrapper.get(`[data-ui="programme.suggestion-${resolution}"]`).trigger('click')
    await flushPromises()
    expect(mockCommands.programmeResolveSuggestion).toHaveBeenCalledOnce()
    expect(mockCommands.programmeResolveSuggestion).toHaveBeenCalledWith({ resolution, transition: {
      programmeId: fixture.snapshot.programme.id, prId: question.prId, questionId: question.id,
      expectedRevision: fixture.snapshot.programme.revision, expectedQuestionHash: question.contentHash,
    } })
    expect(wrapper.find('[data-ui="programme.suggestion-accept"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="programme.question-answer"]').exists()).toBe(resolution === 'accept')
    expect(wrapper.findAll('[data-ui="programme.question"]')).toHaveLength(resolution === 'accept' ? 1 : 0)
  })
})

describe('GcProgrammeView guidance', () => {
  it('explains adding PRs, dependencies, approval and the build window when no programme exists', async () => {
    mockCommands.programmeListForRepository.mockResolvedValue(ok([]))
    const wrapper = mount(GcProgrammeView)
    await flushPromises()
    expect(wrapper.find('[data-ui="empty-state"]').exists()).toBe(true)
    const guide = wrapper.get('[data-ui="programme.guide"]')
    const steps = guide.findAll('[data-guide-step]')
    expect(steps).toHaveLength(PROGRAMME_GUIDE.steps.length)
    expect(PROGRAMME_GUIDE.steps.length).toBeGreaterThan(0)
    for (const step of PROGRAMME_GUIDE.steps) {
      expect(guide.get(`[data-guide-step="${step.id}"]`).text()).toContain(step.detail)
    }
    expect(wrapper.find('[data-ui="programme.approval"]').exists()).toBe(false)
  })

  it('toggles the guidance from the help affordance once a programme has PRs', async () => {
    const wrapper = mount(GcProgrammeView)
    await flushPromises()
    expect(wrapper.find('[data-ui="programme.guide"]').exists()).toBe(false)
    await wrapper.get('[data-ui="programme.help"]').trigger('click')
    expect(wrapper.find('[data-ui="programme.guide"]').exists()).toBe(true)
    await wrapper.get('[data-ui="programme.help"]').trigger('click')
    expect(wrapper.find('[data-ui="programme.guide"]').exists()).toBe(false)
  })
})
