<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcMultiplanReadMark from '@/components/atoms/GcMultiplanReadMark.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcMultiplanRepositoryLabel from '@/components/molecules/GcMultiplanRepositoryLabel.vue'
import GcMultiplanRepositoryUnavailable from '@/components/molecules/GcMultiplanRepositoryUnavailable.vue'
import { useMultiplanRepositoryKind } from '@/composables/useMultiplanRepositoryKind'
import {
  MULTIPLAN_BUCKET_ACTIONS, MULTIPLAN_CI_PRESENTATION,
  MULTIPLAN_STATUS_PRESENTATION, multiplanGroupLabel, multiplanOpenQuestionCount, multiplanReadState,
} from '@/constants/multiplanPresentation'
import type { MultiplanBucket, MultiplanPr, MultiplanSnapshot } from '@/types/generated/bindings'

defineProps<{ pr: MultiplanPr; snapshot: MultiplanSnapshot; bucket: MultiplanBucket }>()
const emit = defineEmits<{ 'open-pr': [prId: string] }>()
const { kindFor } = useMultiplanRepositoryKind()
</script>

<template>
  <GcListRow as="div" :full-title="pr.title" :native-title="false" :data-pr-id="pr.id" data-ui="multiplan.pr-row" layout="stacked" @click="emit('open-pr', pr.id)">
    <div class="flex min-w-0 items-center gap-gc-8">
      <span class="shrink-0 font-semibold text-ac2">{{ pr.key }}</span>
      <span class="min-w-0 flex-1 truncate">{{ pr.title }}</span>
      <GcButton size="sm" :variant="bucket === 'needsAnswer' || bucket === 'needsApproval' ? 'primary' : 'secondary'" data-ui="multiplan.row-action" @click.stop="emit('open-pr', pr.id)">{{ MULTIPLAN_BUCKET_ACTIONS[bucket] }}</GcButton>
    </div>
    <div class="flex min-w-0 flex-wrap items-center gap-gc-6 text-gc-11 text-tx3">
      <GcMultiplanRepositoryLabel :pr="pr" />
      <span>{{ multiplanGroupLabel(snapshot, pr.groupId) }}</span>
      <GcStatusPill v-bind="MULTIPLAN_STATUS_PRESENTATION[pr.status]" />
      <GcStatusPill v-bind="MULTIPLAN_CI_PRESENTATION[pr.ci]" />
      <GcMultiplanReadMark :state="multiplanReadState(snapshot, pr)" :question-count="multiplanOpenQuestionCount(snapshot, pr.id)" />
      <GcMultiplanRepositoryUnavailable v-if="kindFor(pr) !== null" :pr="pr" />
    </div>
  </GcListRow>
</template>
