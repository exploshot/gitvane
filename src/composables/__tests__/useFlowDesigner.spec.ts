import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick, ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { FlowApiError } from '@/api/flows'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowDesigner } from '@/composables/useFlowDesigner'
import { useFlowWorkspaceOperationsStore } from '@/stores/flowWorkspaceOperations'
import { useMessagesStore } from '@/stores/messages'
import type { FlowDefinition } from '@/types/generated/bindings'

const renderFlowYaml = vi.hoisted(() => vi.fn().mockResolvedValue('version: 1'))
const validateFlow = vi.hoisted(() => vi.fn().mockResolvedValue(undefined))
vi.mock('@/api/flows', async importOriginal => ({
  ...(await importOriginal<typeof import('@/api/flows')>()),
  renderFlowYaml,
  validateFlow,
}))

describe('useFlowDesigner', () => {
  beforeEach(() => {
    renderFlowYaml.mockReset().mockResolvedValue('version: 1')
    validateFlow.mockReset().mockResolvedValue(undefined)
  })

  it('keeps edits in undo and redo history through the owning flow operations', async () => {
    setActivePinia(createPinia())
    const draft = ref({ id: 'flow', name: 'Before', nodes: [], edges: [] } as unknown as FlowDefinition)
    const past = ref<FlowDefinition[]>([])
    const future = ref<FlowDefinition[]>([])
    const dirty = ref(false)
    let designer!: ReturnType<typeof useFlowDesigner>
    const wrapper = mount(defineComponent({ setup() {
      designer = useFlowDesigner({
        repositoryPath: () => '/repo',
        draft, past, future, dirty, editor: ref('visual'), selectedNodeId: ref(null), labelInput: ref(null),
        yamlText: ref(''), yamlError: ref(null), yamlErrorLine: ref(null), validationError: ref(null),
        validating: ref(false), pending: ref(false), versionYaml: ref({}), choices: ref({}),
        simulation: ref(null), simulationStep: ref(0), clipboard: ref([]), tab: ref('designer'),
        record: ref(null), operationError: ref(null), availableExecutions: () => [],
        selectedExecution: () => null, persistDraft: vi.fn(),
      } as unknown as Parameters<typeof useFlowDesigner>[0])
      return () => null
    } }))
    designer.edit(definition => { definition.name = 'After' })
    expect(past.value).toHaveLength(1)
    expect(draft.value.name).toBe('After')
    designer.undo()
    expect(draft.value.name).toBe('Before')
    designer.redo()
    expect(draft.value.name).toBe('After')
    expect(dirty.value).toBe(true)
    await nextTick()
    await flushPromises()
    const operation = vi.spyOn(useFlowWorkspaceOperationsStore(), 'run')
    renderFlowYaml.mockClear()
    await designer.switchEditor('yaml')
    expect(operation).toHaveBeenCalledOnce()
    expect(renderFlowYaml).toHaveBeenCalledOnce()
    wrapper.unmount()
  })

  it('uses fallback copy for an inherited YAML error code', async () => {
    setActivePinia(createPinia())
    const draft = ref({ id: 'flow', name: 'Flow', nodes: [], edges: [] } as unknown as FlowDefinition)
    const yamlError = ref<string | null>(null)
    let designer!: ReturnType<typeof useFlowDesigner>
    renderFlowYaml.mockRejectedValueOnce(new FlowApiError({ code: 'constructor', message: 'untrusted text' } as never))
    const wrapper = mount(defineComponent({ setup() {
      designer = useFlowDesigner({
        repositoryPath: () => '/repo', draft, past: ref([]), future: ref([]), dirty: ref(false),
        editor: ref('visual'), selectedNodeId: ref(null), labelInput: ref(null), yamlText: ref(''),
        yamlError, yamlErrorLine: ref(null), validationError: ref(null), validating: ref(false), pending: ref(false),
        versionYaml: ref({}), choices: ref({}), simulation: ref(null), simulationStep: ref(0),
        clipboard: ref([]), tab: ref('designer'), record: ref(null), operationError: ref(null),
        availableExecutions: () => [], selectedExecution: () => null, persistDraft: vi.fn(),
      } as unknown as Parameters<typeof useFlowDesigner>[0])
      return () => null
    } }))
    await designer.switchEditor('yaml')
    expect(yamlError.value).toBe(FLOW_COPY.operationFailed)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', text: FLOW_COPY.operationFailed, count: 1 })
    wrapper.unmount()
  })

  it('does not publish pending validation and YAML failures after unmount', async () => {
    setActivePinia(createPinia())
    const draft = ref<FlowDefinition | null>(null)
    const yamlText = ref('')
    const yamlError = ref<string | null>(null)
    const validationError = ref<string | null>(null)
    let rejectValidation!: (reason: Error) => void
    let rejectRender!: (reason: Error) => void
    validateFlow.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectValidation = reject }))
    renderFlowYaml.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectRender = reject }))
    const wrapper = mount(defineComponent({ setup() {
      useFlowDesigner({
        repositoryPath: () => '/repo', draft, past: ref([]), future: ref([]), dirty: ref(false),
        editor: ref('visual'), selectedNodeId: ref(null), labelInput: ref(null), yamlText,
        yamlError, yamlErrorLine: ref(null), validationError, validating: ref(false), pending: ref(false),
        versionYaml: ref({}), choices: ref({}), simulation: ref(null), simulationStep: ref(0),
        clipboard: ref([]), tab: ref('designer'), record: ref(null), operationError: ref(null),
        availableExecutions: () => [], selectedExecution: () => null, persistDraft: vi.fn(),
      } as unknown as Parameters<typeof useFlowDesigner>[0])
      return () => null
    } }))
    draft.value = { id: 'flow', name: 'Pending', nodes: [], edges: [] } as unknown as FlowDefinition
    await nextTick()
    expect(validateFlow).toHaveBeenCalledOnce()
    expect(renderFlowYaml).toHaveBeenCalledOnce()
    wrapper.unmount()
    rejectValidation(new Error('validation failed'))
    rejectRender(new Error('render failed'))
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(validationError.value).toBeNull()
    expect(yamlError.value).toBeNull()
    expect(yamlText.value).toBe('')
  })
})
