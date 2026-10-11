<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowVersionDetails from '@/components/molecules/GcFlowVersionDetails.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { record, selectedVersionNumber, versionYaml, copyVersion, showVersionYaml } = useFlowWorkspaceContext()
const selectedVersion = computed(() => record.value?.versions.find(version => version.number === selectedVersionNumber.value) ?? null)
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.versionDetails">
    <template #toolbar><span>{{ FLOW_COPY.versionCount }} {{ record?.versions.length }}</span></template>
    <template #actions>
      <GcButton :disabled="!selectedVersion" @click="selectedVersion && copyVersion(selectedVersion.number)">{{ FLOW_COPY.copyToDraft }}</GcButton>
      <GcButton :disabled="!selectedVersion" @click="selectedVersion && showVersionYaml(selectedVersion.number)">{{ FLOW_COPY.viewYaml }}</GcButton>
    </template>
    <template #main>
      <div v-if="record?.versions.length" class="flow-version-list">
        <GcButton v-for="version in record.versions" :key="version.number" size="content" variant="ghost"
          class="flows-version" :aria-current="selectedVersionNumber === version.number ? 'true' : undefined"
          @click="selectedVersionNumber = version.number">
          <strong>{{ FLOW_COPY.version }} {{ version.number }}</strong>
          <small>{{ version.definition.nodes.length }} {{ FLOW_COPY.nodes }} · {{ version.definition.edges.length }} {{ FLOW_COPY.connections }}</small>
        </GcButton>
      </div>
      <div v-else class="flow-version-empty"><GcEmptyState icon="file" :line="FLOW_COPY.noVersions" /></div>
    </template>
    <template #inspector>
      <GcFlowVersionDetails v-if="selectedVersion" :version="selectedVersion" :yaml="versionYaml[selectedVersion.number] ?? null"
        @copy="copyVersion" @view-yaml="showVersionYaml" />
      <GcEmptyState v-else icon="file" :line="FLOW_COPY.selectVersion" />
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-version-list { width: 100%; overflow: auto; }
.flows-version { display: flex; justify-content: space-between; gap: var(--gc-size-12); width: 100%; padding: var(--gc-size-16); text-align: left; border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-version[aria-current='true'] { background: var(--gc-acbg); }
.flows-version small { color: var(--gc-tx3); }
.flow-version-empty { display: grid; flex: 1; place-items: center; }
</style>
