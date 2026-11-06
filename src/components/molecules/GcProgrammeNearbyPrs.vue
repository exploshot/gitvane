<script setup lang="ts">
import { computed, ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcProgrammeRepositoryLabel from '@/components/molecules/GcProgrammeRepositoryLabel.vue'
import GcProgrammeRepositoryUnavailable from '@/components/molecules/GcProgrammeRepositoryUnavailable.vue'
import { useProgrammeRepositoryKind } from '@/composables/useProgrammeRepositoryKind'
import { PROGRAMME_COPY as copy } from '@/constants/programme'
import { programmeRepositoryLabel } from '@/constants/programmeRepository'
import type { ProgrammePr, ProviderPrIdentity } from '@/types/generated/bindings'

const props = defineProps<{ prs: ProgrammePr[]; pending: boolean; loaded: boolean }>()
const emit = defineEmits<{ add: [identity: ProviderPrIdentity] }>()
const query = ref('')
const { kindFor } = useProgrammeRepositoryKind()
const matches = computed(() => props.prs.filter(pr => [pr.key, pr.title, programmeRepositoryLabel(pr), pr.repository.localPath ?? '']
  .some(value => value.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase()))))
</script>

<template>
  <details class="programme-nearby" data-ui="programme.nearby">
    <summary>{{ copy.nearby }} · {{ prs.length }}</summary>
    <GcSearchInput v-model="query" :label="copy.nearbySearch" :placeholder="copy.nearbySearch" />
    <GcEmptyState v-if="loaded && matches.length === 0" icon="pullRequests" :line="copy.nearbyEmpty" />
    <ul v-else>
      <li v-for="pr in matches" :key="pr.id" :data-nearby-id="pr.id">
        <strong>{{ pr.key }}</strong><span>{{ pr.title }}</span><GcProgrammeRepositoryLabel :pr="pr" data-ui="programme.nearby-repository" />
        <GcProgrammeRepositoryUnavailable v-if="kindFor(pr) !== null" :pr="pr" />
        <GcButton v-if="pr.source.kind === 'provider'" :disabled="pending" @click="emit('add', pr.source.identity)">{{ copy.add }}</GcButton>
      </li>
    </ul>
  </details>
</template>

<style scoped>
.programme-nearby { margin: var(--gc-size-16); font-size: var(--gc-size-12); color: var(--gc-tx2); }
summary { cursor: pointer; margin-bottom: var(--gc-size-12); }
ul { margin-top: var(--gc-size-12); }
li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
li span { overflow-wrap: anywhere; }
</style>
