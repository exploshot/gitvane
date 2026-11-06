<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowYamlEditor from '@/components/molecules/GcFlowYamlEditor.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { FLOW_COPY, FLOW_DEFAULT_CONCURRENCY, FLOW_DEFAULT_RETRIES, FLOW_MAX_PARALLEL_AGENTS,
  FLOW_MAX_RETRIES, FLOW_MAX_STEPS, FLOW_PROVIDERS, FLOW_WORKSPACE } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { editor, past, future, pending, canSaveVersion, draft, canvasGraph, selectedNodeId,
  inspectorOpenByTab, selectedNode, labelInput, yamlText, yamlErrorLine, undo, redo, saveDraft, saveVersion,
  switchEditor, moveNodes, connect, deleteEdge, deleteNodes, insertNode, copyNodes,
  pasteNodes, duplicateNodes, autoLayout, focusInspector, setNodeLabel,
  setNodeSetting, edit, applyYaml } = useFlowWorkspaceContext()
const editorOptions = [
  { value: 'visual', label: FLOW_COPY.visual, dataUi: 'flow.editor.visual' },
  { value: 'yaml', label: FLOW_COPY.yaml, dataUi: 'flow.editor.yaml' },
] as const
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.inspector">
    <template #toolbar>
      <GcTabs :model-value="editor" :tabs="editorOptions" :label="FLOW_COPY.editorMode" @update:model-value="switchEditor" />
      <GcIconButton :label="FLOW_COPY.undo" icon="undo" bordered :disabled="past.length === 0" data-ui="flow.undo" @click="undo" />
      <GcIconButton :label="FLOW_COPY.redo" icon="redo" bordered :disabled="future.length === 0" data-ui="flow.redo" @click="redo" />
    </template>
    <template #actions>
      <GcButton v-if="editor === 'yaml'" data-ui="flow.yaml-apply" @click="applyYaml">{{ FLOW_COPY.applyYaml }}</GcButton>
      <GcButton :disabled="pending" data-ui="flow.save-draft" @click="saveDraft">{{ FLOW_COPY.saveDraft }}</GcButton>
      <GcButton variant="primary" :disabled="!canSaveVersion" data-ui="flow.save-version" @click="saveVersion">{{ FLOW_COPY.saveVersion }}</GcButton>
    </template>
    <template #main>
      <GcNodeCanvas v-if="editor === 'visual'" :graph="canvasGraph" mode="edit" :selected-id="selectedNodeId"
        :inspector-open="inspectorOpenByTab.designer" @collapse-inspector="inspectorOpenByTab.designer = false"
        @select="selectedNodeId = $event" @move="moveNodes" @connect="connect" @delete-edge="deleteEdge"
        @delete-nodes="deleteNodes" @insert="insertNode" @copy="copyNodes" @paste="pasteNodes"
        @duplicate="duplicateNodes" @undo="undo" @redo="redo" @layout="autoLayout" @focus="focusInspector" />
      <div v-else class="flow-yaml-main"><GcFlowYamlEditor v-model="yamlText" :error-line="yamlErrorLine" /></div>
    </template>
    <template #inspector>
      <GcEmptyState v-if="!selectedNode" icon="file" :line="FLOW_COPY.noNode" />
      <template v-else>
        <strong>{{ selectedNode.type }}</strong>
        <GcFormField :label="FLOW_COPY.nodeLabel"><GcTextInput ref="labelInput" :value="selectedNode.label" data-ui="flow.node-label" @change="setNodeLabel(($event.target as HTMLInputElement).value)" /></GcFormField>
        <template v-if="selectedNode.type === 'agents.run'">
          <GcFormField :label="FLOW_COPY.role"><GcTextInput :value="selectedNode.settings?.role ?? ''" @change="setNodeSetting('role', ($event.target as HTMLInputElement).value)" /></GcFormField>
          <GcFormField :label="FLOW_COPY.provider"><GcSelect :value="selectedNode.settings?.provider ?? ''" @update:model-value="setNodeSetting('provider', $event)">
            <option v-for="provider in FLOW_PROVIDERS" :key="provider" :value="provider">{{ provider }}</option>
          </GcSelect></GcFormField>
          <GcFormField :label="FLOW_COPY.concurrency"><GcTextInput type="number" min="1" :max="draft?.limits.max_parallel_agents" :value="selectedNode.settings?.concurrency ?? FLOW_DEFAULT_CONCURRENCY" @change="setNodeSetting('concurrency', ($event.target as HTMLInputElement).value)" /></GcFormField>
          <GcFormField :label="FLOW_COPY.workspace"><GcSelect :value="selectedNode.settings?.workspace ?? FLOW_WORKSPACE" @update:model-value="setNodeSetting('workspace', $event)"><option :value="FLOW_WORKSPACE">{{ FLOW_WORKSPACE }}</option></GcSelect></GcFormField>
        </template>
        <GcFormField v-if="selectedNode.type === 'control.retry'" :label="FLOW_COPY.maxAttempts"><GcTextInput type="number" min="1" :max="FLOW_MAX_RETRIES" :value="selectedNode.settings?.max_attempts ?? FLOW_DEFAULT_RETRIES" @change="setNodeSetting('max_attempts', ($event.target as HTMLInputElement).value)" /></GcFormField>
      </template>
      <div v-if="draft" class="flow-limits">
        <GcFormField :label="FLOW_COPY.maxParallelAgents"><GcTextInput type="number" min="1" :max="FLOW_MAX_PARALLEL_AGENTS" :value="draft.limits.max_parallel_agents" @change="edit(definition => { definition.limits.max_parallel_agents = Number(($event.target as HTMLInputElement).value) })" /></GcFormField>
        <GcFormField :label="FLOW_COPY.maxSteps"><GcTextInput type="number" min="1" :max="FLOW_MAX_STEPS" :value="draft.limits.max_steps" @change="edit(definition => { definition.limits.max_steps = Number(($event.target as HTMLInputElement).value) })" /></GcFormField>
      </div>
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-yaml-main { display: flex; flex: 1; flex-direction: column; gap: var(--gc-size-8); min-height: 0; padding: var(--gc-size-12); }
label { display: grid; gap: var(--gc-size-4); margin: var(--gc-size-12) 0; color: var(--gc-tx2); font-size: var(--gc-size-12); }
label input { width: 100%; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
label [role="combobox"] { width: 100%; background: var(--gc-panel); }
.flow-limits { margin-top: var(--gc-size-24); border-top: var(--gc-size-1) solid var(--gc-bd); }
</style>
