import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { defineComponent, ref } from 'vue'
import { useFlowDesigner } from '@/composables/useFlowDesigner'
import type { FlowDefinition } from '@/types/generated/bindings'

describe('useFlowDesigner', () => {
  it('keeps edits in undo and redo history', () => {
    const draft = ref({ id: 'flow', name: 'Before', nodes: [], edges: [] } as unknown as FlowDefinition)
    const past = ref<FlowDefinition[]>([])
    const future = ref<FlowDefinition[]>([])
    const dirty = ref(false)
    let designer!: ReturnType<typeof useFlowDesigner>
    const wrapper = mount(defineComponent({ setup() {
      designer = useFlowDesigner({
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
    wrapper.unmount()
  })
})
