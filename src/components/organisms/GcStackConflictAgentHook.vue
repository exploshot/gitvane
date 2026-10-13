<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { STACK_CONFLICT_AGENT_COPY as copy } from '@/constants/stackConflictAgent'
import { useStackConflictAgent } from '@/composables/useStackConflictAgent'

const props = defineProps<{ repoPath: string; operationId: string; branchName: string }>()
const emit = defineEmits<{ applied: [] }>()
const { showHook, draft, applied, available, busy, start, accept, reject, resolutionLabel, mergedPreview } =
  useStackConflictAgent(props, () => emit('applied'))
</script>

<template>
  <section v-if="showHook" data-stack-conflict-agent class="mt-gc-8 rounded-gc-6 border border-bd p-gc-8">
    <GcButton v-if="draft === null && !applied && (available || busy)" data-stack-conflict-agent-start :disabled="busy" @click="start">
      {{ busy ? copy.running : copy.start }}
    </GcButton>
    <template v-else-if="draft !== null">
      <GcSectionHeader variant="eyebrow" as="h4" :title="copy.draft" />
      <ul>
        <li v-for="resolution in draft.resolutions" :key="resolution.path" class="border-b border-bd py-gc-4 text-gc-11_5">
          <strong class="font-mono">{{ resolution.path }}</strong>
          <span class="ml-gc-8">{{ resolutionLabel(resolution) }}</span>
          <pre v-if="mergedPreview(resolution) !== null" class="mt-gc-4 max-h-48 overflow-auto whitespace-pre-wrap">{{ mergedPreview(resolution) }}</pre>
        </li>
      </ul>
      <div class="mt-gc-8 flex gap-gc-8">
        <GcButton data-stack-conflict-agent-accept variant="primary" :disabled="busy" @click="accept">{{ copy.accept }}</GcButton>
        <GcButton data-stack-conflict-agent-reject :disabled="busy" @click="reject">{{ copy.reject }}</GcButton>
      </div>
    </template>
  </section>
</template>
