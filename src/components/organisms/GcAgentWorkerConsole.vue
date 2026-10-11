<script setup lang="ts">
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { AGENT_CONSOLE_TABS, AGENT_RUN_COPY, AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import type { AgentRunId } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const props = defineProps<{
  context: 'workbench' | 'map'
  runId: AgentRunId
  historyPhase: 'loading' | 'ready' | 'unavailable' | 'error'
  log: { phase: 'loading' | 'ready' | 'unavailable'; text: string }
  partial: boolean
  loadingMore: boolean
  runUnavailable: boolean
}>()
const emit = defineEmits<{ loadMore: [] }>()
const uiPrefix = computed(() => props.context === 'map' ? 'agent-workspace.map' : 'agent-workspace')
const tab = ref<(typeof AGENT_CONSOLE_TABS)[number]>('output')
const backgroundTasks = useBackgroundTasksStore()
watch(tab, value => {
  if (value === 'commands') backgroundTasks.warn({ kind: 'agentRuns', subject: AGENT_WORKBENCH_COPY.source,
    identityKey: `${props.runId}:commands` }, AGENT_WORKBENCH_COPY.commandsUnavailable)
})
const query = ref('')
const lines = computed(() => {
  if (tab.value === 'commands') return ''
  if (props.runUnavailable || props.historyPhase === 'unavailable' || props.historyPhase === 'error') return ''
  if (props.historyPhase === 'loading' || props.log.phase === 'loading') return ''
  if (props.log.phase === 'unavailable') return ''
  if (props.log.text.length === 0) return props.partial ? '' : AGENT_WORKBENCH_COPY.noRecordedLines
  const search = query.value.trim().toLocaleLowerCase()
  if (search.length === 0) return props.log.text
  return props.log.text.split(/\r?\n/).filter(line => line.toLocaleLowerCase().includes(search)).join('\n')
    || AGENT_WORKBENCH_COPY.noMatchingLines
})
</script>

<template>
  <section class="agents-console" :aria-label="AGENT_WORKBENCH_COPY.source">
    <div class="agents-console-tabs">
      <GcButton unstyled v-for="item in AGENT_CONSOLE_TABS" :key="item" type="button" :aria-pressed="tab === item"
        :data-ui="`${uiPrefix}.console.${item}`" @click="tab = item">
        {{ AGENT_WORKBENCH_COPY.consoleTabs[item] }}
      </GcButton>
      <span>{{ AGENT_WORKBENCH_COPY.sourceScope }}</span>
    </div>
    <div class="agents-console-filter">
      <GcTextInput v-model="query" type="search" :aria-label="AGENT_WORKBENCH_COPY.filterLog"
        :placeholder="AGENT_WORKBENCH_COPY.filterLog" :data-ui="`${uiPrefix}.log-filter`" />
      <small>{{ runId }}</small>
    </div>
    <div v-if="partial && tab !== 'commands'" class="agents-console-filter" :data-ui="`${uiPrefix}.log-partial`">
      <GcButton size="row" :disabled="loadingMore" :data-ui="`${uiPrefix}.log-more`" @click="emit('loadMore')">
        {{ AGENT_RUN_COPY.moreHistory }}
      </GcButton>
    </div>
    <pre :data-ui="`${uiPrefix}.console.lines`">{{ lines }}</pre>
  </section>
</template>

<style scoped>
.agents-console { flex: 0 0 auto; height: var(--gc-size-210); min-height: var(--gc-size-120); min-width: 0; border-top: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-diff-surface); display: flex; flex-direction: column; resize: vertical; overflow: auto; }
.agents-console-tabs { display: flex; align-items: center; gap: var(--gc-size-4); padding: 0 var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-console-tabs button { padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-tx2); border-bottom: var(--gc-size-2) solid transparent; white-space: nowrap; }
.agents-console-tabs button[aria-pressed="true"] { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.agents-console-tabs span { margin-left: auto; color: var(--gc-tx3); }
.agents-console-filter { display: flex; align-items: center; gap: var(--gc-size-12); padding: var(--gc-size-8) var(--gc-size-12); }
.agents-console-filter input { width: 100%; max-width: var(--gc-size-260); min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-elev); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.agents-console-filter small { color: var(--gc-tx3); }
.agents-console pre { overflow: auto; flex: 1; min-height: 0; padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-tx2); font-size: var(--gc-size-11); white-space: pre-wrap; }
</style>
