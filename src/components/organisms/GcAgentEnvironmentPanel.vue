<script setup lang="ts">
import { onBeforeUnmount, watch } from 'vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { AGENT_ENVIRONMENT_COPY } from '@/constants/agentEnvironment'
import { useAgentEnvironmentStore } from '@/stores/agentEnvironment'

const props = defineProps<{ repoPath: string | null }>()
const environment = useAgentEnvironmentStore()
watch(() => props.repoPath, path => { void environment.open(path) }, { immediate: true })
onBeforeUnmount(() => environment.reset())
</script>

<template>
  <GcSurface variant="island" class="p-gc-14" data-ui="agent-environment.panel">
    <GcSectionHeader variant="panel" :title="AGENT_ENVIRONMENT_COPY.title" />
    <template v-if="environment.status !== null">
      <p data-ui="agent-environment.configuration">
        {{ environment.status.configured ? AGENT_ENVIRONMENT_COPY.configured : AGENT_ENVIRONMENT_COPY.unconfigured }}
      </p>
      <p v-if="environment.status.configured" data-ui="agent-environment.snapshot-state">
        {{ environment.status.cached ? AGENT_ENVIRONMENT_COPY.cached : AGENT_ENVIRONMENT_COPY.uncached }}
      </p>
      <p v-if="environment.status.snapshotKey !== null" data-ui="agent-environment.snapshot-key">
        {{ AGENT_ENVIRONMENT_COPY.snapshotKey }}: {{ environment.status.snapshotKey }}
      </p>
      <p data-ui="agent-environment.cache">
        {{ AGENT_ENVIRONMENT_COPY.cache(environment.status.entries, environment.status.bytes, environment.status.budgetBytes) }}
      </p>
    </template>
    <div v-if="repoPath !== null" class="flex flex-wrap gap-gc-8">
      <GcButton size="row" :disabled="environment.pending" data-ui="agent-environment.refresh"
        @click="environment.refresh(repoPath)">{{ AGENT_ENVIRONMENT_COPY.refresh }}</GcButton>
      <GcButton size="row" :disabled="environment.pending || environment.status?.configured !== true"
        data-ui="agent-environment.rebuild" @click="environment.rebuild(repoPath)">{{ AGENT_ENVIRONMENT_COPY.rebuild }}</GcButton>
      <GcButton size="row" :disabled="environment.pending" data-ui="agent-environment.prune"
        @click="environment.prune(repoPath)">{{ AGENT_ENVIRONMENT_COPY.prune }}</GcButton>
    </div>
  </GcSurface>
</template>
