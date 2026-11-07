import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { MULTIPLAN_COPY, MULTIPLAN_GUIDE } from '@/constants/multiplan'
import GcMultiplanView from '@/components/views/GcMultiplanView.vue'
import { useMessagesStore } from '@/stores/messages'
import { useMultiplanStore } from '@/stores/multiplan'
import { multiplanAnalysis, multiplanQuestion } from '@/tests/support/multiplanFixtures'
import type { MultiplanAnalysis, MultiplanQuestionMutation } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  multiplanListForRepository: vi.fn(), multiplanShow: vi.fn(), multiplanNearby: vi.fn(),
  multiplanAsk: vi.fn(), multiplanResolveSuggestion: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })

function mutation(analysis: MultiplanAnalysis, questionId: string): MultiplanQuestionMutation {
  const snapshot = analysis.snapshot
  expect(snapshot.questions.length).toBeGreaterThan(0)
  expect(snapshot.prs.length).toBeGreaterThan(0)
  const question = snapshot.questions.find(item => item.id === questionId)
  expect(question).toBeDefined()
  const pr = snapshot.prs.find(item => item.id === question!.prId)
  expect(pr).toBeDefined()
  return { question: question!, decision: null, revision: snapshot.multiplan.revision,
    prContentHash: pr!.contentHash, repositoryState: pr!.repositoryState,
    counts: [{ prId: pr!.id, openCount: snapshot.questions.filter(item => item.prId === pr!.id && item.state === 'open').length }] }
}

async function openPanel() {
  const wrapper = mount(GcMultiplanView)
  await flushPromises()
  const rows = wrapper.findAll('[data-ui="multiplan.board"] [data-ui="multiplan.pr-row"]')
  expect(rows.length).toBeGreaterThan(0)
  await rows[0]!.get('[data-ui="multiplan.row-action"]').trigger('click')
  await flushPromises()
  return wrapper
}

async function fillQuestion(wrapper: Awaited<ReturnType<typeof openPanel>>) {
  await wrapper.get('[data-ui="multiplan.ask-question"]').trigger('click')
  await wrapper.get('[data-ui="multiplan.question-prompt"]').setValue('Which migration?')
  const options = wrapper.findAll('[data-ui="multiplan.question-option"]')
  expect(options).toHaveLength(2)
  await options[0]!.setValue('Incremental')
  await options[1]!.setValue('Atomic')
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  localStorage.clear()
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const fixture = multiplanAnalysis()
  mockCommands.multiplanListForRepository.mockResolvedValue(ok([fixture.snapshot.multiplan]))
  mockCommands.multiplanShow.mockResolvedValue(ok(fixture))
  mockCommands.multiplanNearby.mockResolvedValue(ok([]))
})

describe('GcMultiplanView question controls', () => {
  it('routes manual-question creation from the panel to typed IPC and displays the saved question', async () => {
    const wrapper = await openPanel()
    const saved = useMultiplanStore().analysis!
    const updated = multiplanAnalysis()
    const question = multiplanQuestion({ id: 'manual-question', source: 'manual', ruleId: null, prompt: 'Which migration?',
      options: [{ id: 'option-1', label: 'Incremental' }, { id: 'option-2', label: 'Atomic' }],
      recommendedOptionId: null, recommendationNote: null })
    updated.snapshot.questions.push(question)
    updated.snapshot.multiplan.revision++
    mockCommands.multiplanAsk.mockResolvedValueOnce(ok(mutation(updated, question.id)))
    mockCommands.multiplanShow.mockResolvedValueOnce(ok(updated))
    await fillQuestion(wrapper)
    await wrapper.get('[data-ui="multiplan.question-form"]').trigger('submit')
    await flushPromises()
    expect(mockCommands.multiplanAsk).toHaveBeenCalledOnce()
    expect(mockCommands.multiplanAsk).toHaveBeenCalledWith({ multiplanId: saved.snapshot.multiplan.id, prId: question.prId,
      expectedRevision: saved.snapshot.multiplan.revision, prompt: 'Which migration?', options: ['Incremental', 'Atomic'],
      recommendedOptionIndex: null, recommendationNote: null, required: true })
    const questions = wrapper.findAll('[data-ui="multiplan.question"]')
    expect(questions).toHaveLength(2)
    expect(questions[1]!.text()).toContain('Which migration?')
    expect(wrapper.find('[data-ui="multiplan.question-form"]').exists()).toBe(false)
  })

  it('keeps a refused manual draft and reports the IPC failure only through Message centre', async () => {
    const wrapper = await openPanel()
    const saved = useMultiplanStore().analysis
    mockCommands.multiplanAsk.mockResolvedValueOnce({ status: 'error', error: { code: 'multiplan_revision_stale', message: 'Refresh the stale question revision' } })
    await fillQuestion(wrapper)
    await wrapper.get('[data-ui="multiplan.question-form"]').trigger('submit')
    await flushPromises()
    expect(mockCommands.multiplanAsk).toHaveBeenCalledOnce()
    expect(useMultiplanStore().analysis).toBe(saved)
    expect(wrapper.get<HTMLInputElement>('[data-ui="multiplan.question-prompt"]').element.value).toBe('Which migration?')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]!.text).toContain('Refresh the stale question revision')
    expect(wrapper.text()).not.toContain('Refresh the stale question revision')
  })

  it.each(['accept', 'dismiss'] as const)('routes a suggestion %s to IPC and displays the backend transition', async resolution => {
    const fixture = multiplanAnalysis()
    fixture.snapshot.questions = [multiplanQuestion({ source: 'agent', ruleId: null, state: 'suggested' })]
    mockCommands.multiplanShow.mockResolvedValue(ok(fixture))
    const wrapper = await openPanel()
    expect(wrapper.findAll('[data-ui="multiplan.question"]')).toHaveLength(1)
    const updated = structuredClone(fixture)
    updated.snapshot.multiplan.revision++
    updated.snapshot.questions[0]!.state = resolution === 'accept' ? 'open' : 'withdrawn'
    const question = fixture.snapshot.questions[0]!
    mockCommands.multiplanResolveSuggestion.mockResolvedValueOnce(ok(mutation(updated, question.id)))
    mockCommands.multiplanShow.mockResolvedValueOnce(ok(updated))
    await wrapper.get(`[data-ui="multiplan.suggestion-${resolution}"]`).trigger('click')
    await flushPromises()
    expect(mockCommands.multiplanResolveSuggestion).toHaveBeenCalledOnce()
    expect(mockCommands.multiplanResolveSuggestion).toHaveBeenCalledWith({ resolution, transition: {
      multiplanId: fixture.snapshot.multiplan.id, prId: question.prId, questionId: question.id,
      expectedRevision: fixture.snapshot.multiplan.revision, expectedQuestionHash: question.contentHash,
    } })
    expect(wrapper.find('[data-ui="multiplan.suggestion-accept"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="multiplan.question-answer"]').exists()).toBe(resolution === 'accept')
    expect(wrapper.findAll('[data-ui="multiplan.question"]')).toHaveLength(resolution === 'accept' ? 1 : 0)
  })
})

describe('GcMultiplanView guidance', () => {
  it('explains adding PRs, dependencies, approval and the build window when no multiplan exists', async () => {
    mockCommands.multiplanListForRepository.mockResolvedValue(ok([]))
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    expect(wrapper.find('[data-ui="empty-state"]').exists()).toBe(true)
    const guide = wrapper.get('[data-ui="multiplan.guide"]')
    const steps = guide.findAll('[data-guide-step]')
    expect(steps).toHaveLength(MULTIPLAN_GUIDE.steps.length)
    expect(MULTIPLAN_GUIDE.steps.length).toBeGreaterThan(0)
    for (const step of MULTIPLAN_GUIDE.steps) {
      expect(guide.get(`[data-guide-step="${step.id}"]`).text()).toContain(step.detail)
    }
    expect(wrapper.find('[data-ui="multiplan.approval"]').exists()).toBe(false)
  })

  it('toggles the guidance from the help affordance once a multiplan has PRs', async () => {
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(false)
    await wrapper.get('[data-ui="multiplan.help"]').trigger('click')
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(true)
    await wrapper.get('[data-ui="multiplan.help"]').trigger('click')
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(false)
  })
})

describe('GcMultiplanView usability', () => {
  it('lets the user hide the guide with no multiplan and keeps it hidden after reload', async () => {
    mockCommands.multiplanListForRepository.mockResolvedValue(ok([]))
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(true)
    await wrapper.get('[data-ui="multiplan.help"]').trigger('click')
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(false)
    wrapper.unmount()
    setActivePinia(createPinia())
    const reloaded = mount(GcMultiplanView)
    await flushPromises()
    expect(reloaded.find('[data-ui="multiplan.guide"]').exists()).toBe(false)
  })

  it('lets the user hide the guide for a multiplan with zero PRs', async () => {
    const empty = multiplanAnalysis()
    empty.snapshot.prs = []
    empty.board = []
    empty.next = []
    mockCommands.multiplanShow.mockResolvedValue(ok(empty))
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="multiplan.approval"]').exists()).toBe(false)
    await wrapper.get('[data-ui="multiplan.help"]').trigger('click')
    expect(wrapper.find('[data-ui="multiplan.guide"]').exists()).toBe(false)
  })

  it('shows the approval panel once the multiplan has PRs', async () => {
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    expect(wrapper.find('[data-ui="multiplan.approval"]').exists()).toBe(true)
  })

  it('explains why Create empty multiplan is disabled until a name is entered', async () => {
    mockCommands.multiplanListForRepository.mockResolvedValue(ok([]))
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    const create = wrapper.get('[data-ui="multiplan.create"]')
    expect(create.attributes('disabled')).toBeDefined()
    expect(create.attributes('title')).toBe(MULTIPLAN_COPY.createNameRequired)
    expect(wrapper.get('[data-ui="multiplan.create-hint"]').text()).toBe(MULTIPLAN_COPY.createNameRequired)
    await wrapper.get('input').setValue('Release')
    expect(wrapper.get('[data-ui="multiplan.create"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.find('[data-ui="multiplan.create-hint"]').exists()).toBe(false)
  })

  it('shares one search query between the work queue and the candidate list', async () => {
    const wrapper = mount(GcMultiplanView)
    await flushPromises()
    await wrapper.get('[data-ui="multiplan.search"]').setValue('shared-term')
    const nearbyInput = wrapper.get('[data-ui="multiplan.nearby"] input')
    expect((nearbyInput.element as HTMLInputElement).value).toBe('shared-term')
  })
})
