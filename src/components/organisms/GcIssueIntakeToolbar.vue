<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { ISSUE_FILTER_IDS, ISSUE_SORT_OPTIONS, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_STATE_OPTIONS, REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues'
import type { useIssueIntake } from '@/composables/useIssueIntake'

type Intake = ReturnType<typeof useIssueIntake>
defineProps<{
  repoPath: string | null
  search: Intake['search']['value']
  source: Intake['source']['value']
  filter: Intake['filter']['value']
  sort: Intake['sort']['value']
  issueState: Intake['issueState']['value']
  syncTooltip: Intake['syncTooltip']['value']
  syncIndicator: Intake['syncIndicator']['value']
  loading: boolean
  trackerLoading: boolean
}>()
const emit = defineEmits<{
  'update:search': [value: Intake['search']['value']]
  'update:source': [value: Intake['source']['value']]
  'update:filter': [value: Intake['filter']['value']]
  'update:sort': [value: Intake['sort']['value']]
  'update:issueState': [value: Intake['issueState']['value']]
  refresh: []
}>()
const stateTabs = ISSUE_STATE_OPTIONS.map(option => ({ id: option.id, label: option.label }))
</script>

<template>
    <GcToolbar :label="copy.title" surface data-ui="workspace.toolbar">
      <template #start><h1 class="issue-heading">{{ copy.title }}</h1></template>
      <template #center>
      <GcSearchInput :model-value="search" @update:model-value="emit('update:search', $event)" class="issue-search" :label="copy.searchLabel" :placeholder="copy.searchPlaceholder" />
      <GcTabs class="issue-pills" :label="copy.stateFilter" :model-value="issueState"
        :tabs="stateTabs.map(tab => ({ ...tab, disabled: tab.id === ISSUE_STATE_IDS.closed && (source === ISSUE_SOURCE_IDS.all || source === ISSUE_SOURCE_IDS.youtrack || source === ISSUE_SOURCE_IDS.jira) }))"
        @update:model-value="emit('update:issueState', $event)" />
      </template>
      <template #end>
      <GcFormField visually-hidden class="issue-select" :label="copy.source">
        <GcSelect :model-value="source" @update:model-value="emit('update:source', $event as Intake['source']['value'])" :aria-label="copy.source">
          <option :value="ISSUE_SOURCE_IDS.all">{{ copy.allSources }}</option>
          <option :value="ISSUE_SOURCE_IDS.github">{{ copy.github }}</option>
          <option :value="ISSUE_SOURCE_IDS.gitlab">{{ copy.gitlab }}</option>
          <option :value="ISSUE_SOURCE_IDS.youtrack">{{ copy.youtrack }}</option>
          <option :value="ISSUE_SOURCE_IDS.jira">{{ copy.jira }}</option>
        </GcSelect>
      </GcFormField>
      <GcFormField visually-hidden class="issue-select" :label="copy.filter">
        <GcSelect :model-value="filter" @update:model-value="emit('update:filter', $event as Intake['filter']['value'])" :aria-label="copy.filter">
          <option :value="ISSUE_FILTER_IDS.open">{{ copy.allOpen }}</option>
          <option :value="ISSUE_FILTER_IDS.assigned">{{ copy.assigned }}</option>
          <option :value="ISSUE_FILTER_IDS.mentioned">{{ copy.mentioned }}</option>
        </GcSelect>
      </GcFormField>
      <GcFormField visually-hidden class="issue-select" :label="copy.sort">
        <GcSelect :model-value="sort" @update:model-value="emit('update:sort', $event as Intake['sort']['value'])" :aria-label="copy.sort">
          <option v-for="option in ISSUE_SORT_OPTIONS" :key="option.id" :value="option.id">{{ option.label }}</option>
        </GcSelect>
      </GcFormField>
      <div class="issue-sync">
        <GcTooltip v-if="repoPath !== null" v-slot="{ describedBy }" :text="syncTooltip">
          <GcButton size="sm" data-ui="issues.refresh" type="button" :disabled="loading || trackerLoading" :aria-busy="loading || trackerLoading" :aria-describedby="describedBy" @click="emit('refresh')">
            <GcIcon v-if="loading || trackerLoading" name="spinner" size="control" class="issue-spin" />
            <span v-else-if="syncIndicator !== 'idle'" data-ui="issues.sync-indicator" class="issue-sync-dot" :class="syncIndicator === 'error' ? 'bg-red' : 'bg-amber'" />
            {{ copy.refresh }}
          </GcButton>
        </GcTooltip>
      </div>
      </template>
    </GcToolbar>
</template>

<style scoped>
.issue-heading { font-size: var(--gc-size-13); font-weight: 650; white-space: nowrap; }
.issue-search { flex: 1; min-width: var(--gc-size-168); }
.issue-select select { max-width: var(--gc-size-150); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); padding: var(--gc-size-5) var(--gc-size-8); color: var(--gc-tx); background: var(--gc-panel); font-size: var(--gc-size-12); }
.issue-sync { display: flex; align-items: center; gap: var(--gc-size-8); margin-left: auto; white-space: nowrap; }
.issue-spin { animation: issue-spin 1s linear infinite; }
.issue-sync-dot { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: var(--gc-round); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
@keyframes issue-spin { to { transform: rotate(360deg); } }
</style>
