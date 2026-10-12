<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { PREVIEW_COPY as copy, PREVIEW_ADAPTER_PROTOCOL_VERSION } from '@/constants/preview'
import type { PreviewAdapterSnapshot } from '@/types/generated/bindings'

defineProps<{
  visibleAdapter: PreviewAdapterSnapshot | null
  adapterMessage: string
  changedMappingStatus: 'available' | 'unsupported' | 'unavailable'
  mappedInstances: PreviewAdapterSnapshot['instances']
  unmappedPaths: string[]
  unreportedSveltePaths: string[]
  changedPaths?: string[] | null
  selectedPath?: string | null
}>()
const emit = defineEmits<{ focus: [instanceId: string] }>()
</script>

<template>
    <section class="preview-adapter" :aria-label="copy.adapter" :data-mapping-status="changedMappingStatus" data-ui="preview.adapter">
      <GcSectionHeader variant="panel" as="h3" :title="copy.adapter" />
      <p>{{ copy.adapterProtocol(PREVIEW_ADAPTER_PROTOCOL_VERSION) }}</p>
      <p>{{ adapterMessage }}</p>
      <p v-if="visibleAdapter?.status === 'unsupported'">{{ copy.adapterUnsupported }}</p>
      <p v-if="visibleAdapter?.adapterName && visibleAdapter.adapterVersion && visibleAdapter.status !== 'available'">{{ copy.adapterReady(visibleAdapter.adapterName, visibleAdapter.adapterVersion) }}</p>
      <p v-if="visibleAdapter?.buildMode === 'developmentSsrHydrated'">{{ copy.adapterSsr }}</p>
      <p v-if="visibleAdapter?.buildMode === 'productionNoMetadata'">{{ copy.adapterProduction }}</p>
      <template v-if="visibleAdapter?.status === 'available'">
        <GcEmptyState v-if="!visibleAdapter.capabilities.includes('focus')" icon="file" :line="copy.adapterNoFocus" />
        <GcEmptyState v-else-if="mappedInstances.length === 0 && changedMappingStatus !== 'unavailable'" data-state="unsupported" icon="file" :line="visibleAdapter.adapterName === 'svelte' && visibleAdapter.instances.length > 0 ? copy.adapterNoChangedInstances : visibleAdapter.adapterName === 'vue' && changedPaths !== undefined ? copy.adapterNoChangedInstances : selectedPath ? copy.adapterSourceUnsupported : copy.adapterEmpty" />
        <ul v-else-if="mappedInstances.length > 0">
          <li v-for="instance in mappedInstances" :key="instance.instanceId">
            <code>{{ visibleAdapter.adapterName === 'vue' && instance.source.evidence === 'runtimeComponent' ? instance.source.path : copy.adapterSource(instance.source.path, instance.source.line, instance.source.column) }}</code>
            <span>{{ instance.instanceId }}</span>
            <GcButton v-if="visibleAdapter.capabilities.includes('focus')" :aria-label="`${copy.adapterFocus}: ${instance.instanceId}`"
              @click="emit('focus', instance.instanceId)">{{ copy.adapterFocus }}</GcButton>
          </li>
        </ul>
        <p v-if="unmappedPaths.length > 0">{{ copy.adapterUnmappedChanged(unmappedPaths.length) }}</p>
        <p v-for="path in unreportedSveltePaths" :key="path">{{ copy.adapterSourceNotReported(path) }}</p>
        <div v-if="visibleAdapter.routeCandidates.length > 0">
          <GcSectionHeader variant="eyebrow" as="h4" :title="copy.adapterRoutes" />
          <p>{{ copy.adapterRoutesHint }}</p>
          <ul><li v-for="candidate in visibleAdapter.routeCandidates" :key="candidate.route"><code>{{ candidate.route }}</code></li></ul>
        </div>
      </template>
    </section>
</template>

<style scoped>
.preview-adapter { max-height: 30%; overflow: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-8); }
.preview-adapter li { display: flex; align-items: center; gap: var(--gc-size-8); }
.preview-adapter li code { overflow-wrap: anywhere; }
</style>
