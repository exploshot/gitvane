<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcFlowVersionDetails from '@/components/molecules/GcFlowVersionDetails.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { record, selectedVersionNumber, versionYaml, copyVersion, showVersionYaml } = useFlowWorkspaceContext()
const selectedVersion = computed(() => record.value?.versions.find(version => version.number === selectedVersionNumber.value) ?? null)
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.versionDetails">
    <template #toolbar><span>{{ FLOW_COPY.versionCount }} <GcCountBadge :count="record?.versions.length ?? 0" /></span></template>
    <template #actions>
      <GcButton :disabled="!selectedVersion" @click="selectedVersion && copyVersion(selectedVersion.number)">{{ FLOW_COPY.copyToDraft }}</GcButton>
      <GcButton :disabled="!selectedVersion" @click="selectedVersion && showVersionYaml(selectedVersion.number)">{{ FLOW_COPY.viewYaml }}</GcButton>
    </template>
    <template #main>
      <div v-if="record?.versions.length" class="flow-version-list">
        <GcListRow :full-title="`${FLOW_COPY.version} ${version.number}`" v-for="version in record.versions" :key="version.number"
          :selected="selectedVersionNumber === version.number"
          @click="selectedVersionNumber = version.number">
          <template #title><strong>{{ FLOW_COPY.version }} {{ version.number }}</strong></template>
          <template #meta><small>{{ version.definition.nodes.length }} {{ FLOW_COPY.nodes }} · {{ version.definition.edges.length }} {{ FLOW_COPY.connections }}</small></template>
        </GcListRow>
      </div>
      <GcEmptyState v-else layout="stage" icon="file" :line="FLOW_COPY.noVersions" />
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
</style>
