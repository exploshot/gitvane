<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcMultiplanRepositoryLabel from '@/components/molecules/GcMultiplanRepositoryLabel.vue'
import GcMultiplanRepositoryUnavailable from '@/components/molecules/GcMultiplanRepositoryUnavailable.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import { useMultiplanRepositoryKind } from '@/composables/useMultiplanRepositoryKind'
import { MULTIPLAN_COPY as copy } from '@/constants/multiplan'
import { multiplanRepositoryLabel } from '@/constants/multiplanRepository'
import type { MultiplanPr, ProviderPrIdentity } from '@/types/generated/bindings'

const ALL_REPOSITORIES = ''
const props = defineProps<{ prs: MultiplanPr[]; pending: boolean; loaded: boolean }>()
const emit = defineEmits<{ add: [identity: ProviderPrIdentity]; 'add-many': [identities: ProviderPrIdentity[]] }>()
const query = defineModel<string>('query', { default: '' })
const repositoryFilter = ref(ALL_REPOSITORIES)
const selectedIds = ref<string[]>([])
const { kindFor } = useMultiplanRepositoryKind()
const repositoryOptions = computed(() => [{ value: ALL_REPOSITORIES, label: copy.allRepositories },
  ...[...new Set(props.prs.map(multiplanRepositoryLabel))].sort().map(label => ({ value: label, label }))])
const matches = computed(() => {
  const search = query.value.trim().toLocaleLowerCase()
  return props.prs.filter(pr => (repositoryFilter.value === ALL_REPOSITORIES || multiplanRepositoryLabel(pr) === repositoryFilter.value)
    && [pr.key, pr.title, multiplanRepositoryLabel(pr), pr.repository.localPath ?? ''].some(value => value.toLocaleLowerCase().includes(search)))
})
const selected = computed(() => matches.value.flatMap(pr => pr.source.kind === 'provider' && selectedIds.value.includes(pr.id) ? [pr.source.identity] : []))
const addSelectedHint = computed(() => props.pending ? copy.addSelectedBusy : selected.value.length === 0 ? copy.addSelectedNone : undefined)

watch(() => props.prs, prs => { selectedIds.value = selectedIds.value.filter(id => prs.some(pr => pr.id === id)) })
watch(repositoryOptions, options => {
  if (!options.some(option => option.value === repositoryFilter.value)) repositoryFilter.value = ALL_REPOSITORIES
})

function toggle(id: string, checked: boolean): void {
  selectedIds.value = checked ? [...selectedIds.value, id] : selectedIds.value.filter(item => item !== id)
}
</script>

<template>
  <details class="multiplan-nearby" data-ui="multiplan.nearby">
    <summary>{{ copy.nearby }} · {{ prs.length }}</summary>
    <div class="multiplan-nearby__filters">
      <GcSearchInput v-model="query" :label="copy.nearbySearch" :placeholder="copy.nearbySearch" />
      <GcFormField :label="copy.repositoryFilter"><GcSelect v-model="repositoryFilter" surface="raised" size="compact" :options="repositoryOptions" data-ui="multiplan.nearby-filter-repository" /></GcFormField>
      <GcButton :disabled="pending || selected.length === 0" :title="addSelectedHint" data-ui="multiplan.nearby-add-selected" @click="emit('add-many', selected)">{{ copy.addSelected(selected.length) }}</GcButton>
      <small v-if="addSelectedHint !== undefined" data-ui="multiplan.nearby-add-selected-hint">{{ addSelectedHint }}</small>
    </div>
    <GcEmptyState v-if="loaded && matches.length === 0" icon="pullRequests" :line="copy.nearbyEmpty" />
    <ul v-else>
      <li v-for="pr in matches" :key="pr.id" :data-nearby-id="pr.id">
        <GcCheckbox v-if="pr.source.kind === 'provider'" :model-value="selectedIds.includes(pr.id)" :label="copy.selectCandidate(pr.key)" :disabled="pending" data-ui="multiplan.nearby-select" @update:model-value="toggle(pr.id, $event)" />
        <strong>{{ pr.key }}</strong><span>{{ pr.title }}</span><GcMultiplanRepositoryLabel :pr="pr" data-ui="multiplan.nearby-repository" />
        <GcMultiplanRepositoryUnavailable v-if="kindFor(pr) !== null" :pr="pr" />
        <GcButton v-if="pr.source.kind === 'provider'" :disabled="pending" @click="emit('add', pr.source.identity)">{{ copy.add }}</GcButton>
      </li>
    </ul>
  </details>
</template>

<style scoped>
.multiplan-nearby { margin: var(--gc-size-16); font-size: var(--gc-size-12); color: var(--gc-tx2); }
small { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.multiplan-nearby__filters { display: flex; flex-wrap: wrap; align-items: end; gap: var(--gc-size-8); }
summary { cursor: pointer; margin-bottom: var(--gc-size-12); }
ul { margin-top: var(--gc-size-12); }
li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
li span { overflow-wrap: anywhere; }
</style>
