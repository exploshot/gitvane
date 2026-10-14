<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import { STACK_CANDIDATE_MAX_ADOPT_OVERLAPS, STACK_COPY } from '@/constants/stacks'

defineProps<{
  id: string
  trunkBranch: string
  branches: string[]
  overlappingStackIds: string[]
  busy: boolean
}>()

const emit = defineEmits<{ adopt: [id: string, savedStackId: string | null] }>()
</script>

<template>
  <GcListRow :full-title="STACK_COPY.discoveryCandidateTitle([trunkBranch, ...branches])" as="div" role="group" tabindex="-1" density="compact" :data-stack-candidate="id">
    <template #title>
      <span class="flex min-w-0 items-center overflow-x-auto whitespace-nowrap">
        <span class="flex min-w-0 items-center gap-gc-6 overflow-hidden truncate whitespace-nowrap">
          <GcBranchChip :name="trunkBranch" class="min-w-0 max-w-full" />
          <template v-for="branch in branches" :key="branch">
            <GcIcon name="chevronRight" size="tiny" class="shrink-0 text-tx3" aria-hidden="true" />
            <GcBranchChip :name="branch" class="min-w-0 max-w-full" />
          </template>
        </span>
      </span>
    </template>
    <template v-if="overlappingStackIds.length > 0" #subtitle>
      {{ STACK_COPY.discoveryOverlap(overlappingStackIds.join(', ')) }}
    </template>
    <template v-if="overlappingStackIds.length <= STACK_CANDIDATE_MAX_ADOPT_OVERLAPS" #actions>
      <GcButton
        size="sm" variant="secondary" :data-stack-adopt-candidate="id" :disabled="busy"
        @click="emit('adopt', id, overlappingStackIds[0] ?? null)"
      >{{ overlappingStackIds.length === 0 ? STACK_COPY.discoveryAdopt : STACK_COPY.discoveryAdoptInto }}</GcButton>
    </template>
  </GcListRow>
</template>
