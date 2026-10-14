<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { provide } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowStartExecution from '@/components/molecules/GcFlowStartExecution.vue'
import GcFlowOverview from '@/components/organisms/GcFlowOverview.vue'
import GcFlowDesigner from '@/components/organisms/GcFlowDesigner.vue'
import GcFlowRuns from '@/components/organisms/GcFlowRuns.vue'
import GcFlowSimulations from '@/components/organisms/GcFlowSimulations.vue'
import GcFlowVersions from '@/components/organisms/GcFlowVersions.vue'
import { FLOW_COPY, FLOW_TABS } from '@/constants/flows'
import { flowWorkspaceKey, useFlowWorkspace, type FlowViewEmit, type FlowViewProps } from '@/composables/useFlowWorkspace'

const props = defineProps<FlowViewProps>()
const emit = defineEmits<FlowViewEmit>()
const workspace = useFlowWorkspace(props, emit)
provide(flowWorkspaceKey, workspace)
const { phase, record, draft, query, tab, nameDialog, newName, importOpen, importText,
  pending, filteredSummaries, dirty, runModalOpen, packageTitle, packageBrief, packagePlan, packageTargetBranch,
  checkpointPending, refresh, create, importYaml, readImportFile, openFlow, duplicate,
  setArchived, back, startExecution, runIsolationUnavailable, runIsolationReason, showOsSandboxOptIn,
  repositoryOptIn, repositoryOptInPending, enableOsSandbox, openIsolationSettings } = workspace
const flowTabs = FLOW_TABS.map(id => ({ id, label: FLOW_COPY[id], dataUi: `flow.tab.${id}` }))
</script>

<template>
  <GcSurface variant="island" class="flows-view" data-ui="agent-workspace.flows">
    <template v-if="phase === 'unavailable'"><GcButton @click="refresh">{{ FLOW_COPY.retry }}</GcButton></template>
    <template v-else-if="phase === 'loading'"><div data-ui="flow.loading" /></template>
    <template v-else-if="record === null || draft === null">
      <header class="flows-head">
        <div><h2>{{ FLOW_COPY.title }}</h2><p>{{ FLOW_COPY.subtitle }}</p></div>
        <div class="flows-actions">
          <GcButton @click="importOpen = true">{{ FLOW_COPY.importYaml }}</GcButton>
          <GcButton variant="primary" data-ui="flow.new" @click="nameDialog = true">{{ FLOW_COPY.newFlow }}</GcButton>
        </div>
      </header>

      <div v-if="nameDialog" class="flows-dialog">
        <GcFormField :label="FLOW_COPY.newFlowName"><GcTextInput v-model="newName" class="flows-dialog-field" data-ui="flow.new-name" /></GcFormField>
        <GcButton @click="nameDialog = false">{{ FLOW_COPY.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!newName.trim() || pending" data-ui="flow.create" @click="create">{{ FLOW_COPY.create }}</GcButton>
      </div>
      <div v-if="importOpen" class="flows-dialog">
        <GcFormField :label="FLOW_COPY.importText"><GcTextarea v-model="importText" class="flows-dialog-field flows-dialog-textarea" data-ui="flow.import-text" /></GcFormField>
        <GcFormField :label="FLOW_COPY.importFile"><GcTextInput type="file" class="flows-dialog-field" accept=".yaml,.yml,text/yaml" @change="readImportFile" /></GcFormField>
        <GcButton @click="importOpen = false">{{ FLOW_COPY.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!importText.trim() || pending" @click="importYaml">{{ FLOW_COPY.importYaml }}</GcButton>
      </div>
      <GcToolbar :label="FLOW_COPY.search" density="compact" bordered><template #start><GcSearchInput v-model="query" :label="FLOW_COPY.search" :placeholder="FLOW_COPY.search" /></template></GcToolbar>
      <GcEmptyState v-if="filteredSummaries.length === 0" icon="agents" :line="FLOW_COPY.emptyLibrary" />
      <div v-else class="flows-library">
        <article v-for="flow in filteredSummaries" :key="flow.id" class="flows-library-row" :data-flow="flow.id">
          <div><h3>{{ flow.name }}</h3><small>{{ flow.archived ? FLOW_COPY.archived : FLOW_COPY.active }} · v{{ flow.latest_version }}</small></div>
          <div class="flows-actions">
            <GcButton @click="openFlow(flow.id)">{{ FLOW_COPY.open }}</GcButton>
            <GcButton @click="duplicate(flow.id)">{{ FLOW_COPY.duplicate }}</GcButton>
            <GcButton @click="setArchived(flow.id, !flow.archived)">{{ flow.archived ? FLOW_COPY.restore : FLOW_COPY.archive }}</GcButton>
          </div>
        </article>
      </div>
    </template>
    <template v-else>
      <header class="flows-head">
        <div class="flows-title"><div class="flows-breadcrumb">
          <GcButton size="content" variant="ghost" type="button" @click="back">{{ FLOW_COPY.back }}</GcButton><span>/</span><h2>{{ draft.name }}</h2>
          <small v-if="dirty">{{ FLOW_COPY.changesUnsaved }}</small>
        </div><p>{{ FLOW_COPY.subtitle }}</p></div>
        <div class="flow-run-availability">
          <GcButton variant="primary" :disabled="!record.versions.length || runIsolationUnavailable" data-ui="flow.run" @click="runModalOpen = true">{{ FLOW_COPY.runFlow }}</GcButton>
          <div v-if="runIsolationUnavailable" data-ui="flow.isolation-unavailable">
            <p>{{ runIsolationReason }}</p>
            <GcButton v-if="showOsSandboxOptIn" size="content" variant="ghost" data-ui="flow.os-sandbox-opt-in"
              :disabled="repositoryOptInPending" @click="enableOsSandbox">{{ repositoryOptIn === 'unavailable' ? FLOW_COPY.retry : FLOW_COPY.enableOsSandbox }}</GcButton>
            <GcButton v-else size="content" variant="ghost"
              data-ui="flow.isolation-settings" @click="openIsolationSettings">{{ FLOW_COPY.isolationSettings }}</GcButton>
          </div>
        </div>
      </header>
      <GcTabs v-model="tab" class="flows-tabs" variant="underline" :label="FLOW_COPY.title" :tabs="flowTabs" />

      <GcFlowOverview v-if="tab === 'overview'" />
      <GcFlowDesigner v-else-if="tab === 'designer'" />
      <GcFlowRuns v-else-if="tab === 'runs'" />
      <GcFlowSimulations v-else-if="tab === 'simulations'" />
      <GcFlowVersions v-else />
      <GcModal :open="runModalOpen" :title="FLOW_COPY.runFlow" @close="runModalOpen = false">
        <GcFlowStartExecution v-model:title="packageTitle" v-model:brief="packageBrief" v-model:plan="packagePlan"
          v-model:target-branch="packageTargetBranch"
          :open="runModalOpen" :unavailable="!record.versions.length || !props.repositoryPath || checkpointPending || runIsolationUnavailable"
          @cancel="runModalOpen = false" @start="startExecution" />
      </GcModal>
    </template>
  </GcSurface>
</template>

<style scoped>
.flows-view { display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.flows-head { display: flex; flex: none; align-items: flex-start; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-head h2 { font-size: var(--gc-size-18); font-weight: 650; }
.flows-head p, .flows-breadcrumb small { color: var(--gc-tx3); font-size: var(--gc-size-12); }
.flow-run-availability { display: grid; justify-items: end; gap: var(--gc-size-4); }
.flow-run-availability > div { display: flex; align-items: center; gap: var(--gc-size-8); }
.flows-title { display: grid; gap: var(--gc-size-4); min-width: 0; }
.flows-breadcrumb, .flows-actions { display: flex; align-items: center; gap: var(--gc-size-8); }
.flows-breadcrumb button { color: var(--gc-ac2); }
.flows-tabs { overflow-x: auto; }
.flows-dialog { display: flex; align-items: end; gap: var(--gc-size-8); padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-dialog label { flex: 1; }
.flows-dialog-field { width: 100%; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flows-dialog-textarea { min-height: var(--gc-size-120); }
.flows-library { overflow: auto; padding: 0 var(--gc-size-16) var(--gc-size-16); }
.flows-library-row { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-library-row h3 { font-weight: 650; }
.flows-library-row small { display: block; color: var(--gc-tx3); }
</style>
