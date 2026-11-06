<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcProgrammeReadMark from '@/components/atoms/GcProgrammeReadMark.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcProgrammeRepositoryLabel from '@/components/molecules/GcProgrammeRepositoryLabel.vue'
import GcProgrammeRepositoryUnavailable from '@/components/molecules/GcProgrammeRepositoryUnavailable.vue'
import { useProgrammeRepositoryKind } from '@/composables/useProgrammeRepositoryKind'
import {
  PROGRAMME_BUCKET_ACTIONS, PROGRAMME_CI_PRESENTATION,
  PROGRAMME_STATUS_PRESENTATION, programmeGroupLabel, programmeOpenQuestionCount, programmeReadState,
} from '@/constants/programmePresentation'
import type { ProgrammeBucket, ProgrammePr, ProgrammeSnapshot } from '@/types/generated/bindings'

defineProps<{ pr: ProgrammePr; snapshot: ProgrammeSnapshot; bucket: ProgrammeBucket }>()
const emit = defineEmits<{ 'open-pr': [prId: string] }>()
const { kindFor } = useProgrammeRepositoryKind()
</script>

<template>
  <GcListRow as="div" :full-title="pr.title" :native-title="false" :data-pr-id="pr.id" data-ui="programme.pr-row" layout="stacked" @click="emit('open-pr', pr.id)">
    <div class="flex min-w-0 items-center gap-gc-8">
      <span class="shrink-0 font-semibold text-ac2">{{ pr.key }}</span>
      <span class="min-w-0 flex-1 truncate">{{ pr.title }}</span>
      <GcButton size="sm" :variant="bucket === 'needsAnswer' || bucket === 'needsApproval' ? 'primary' : 'secondary'" data-ui="programme.row-action" @click.stop="emit('open-pr', pr.id)">{{ PROGRAMME_BUCKET_ACTIONS[bucket] }}</GcButton>
    </div>
    <div class="flex min-w-0 flex-wrap items-center gap-gc-6 text-gc-11 text-tx3">
      <GcProgrammeRepositoryLabel :pr="pr" />
      <span>{{ programmeGroupLabel(snapshot, pr.groupId) }}</span>
      <GcStatusPill v-bind="PROGRAMME_STATUS_PRESENTATION[pr.status]" />
      <GcStatusPill v-bind="PROGRAMME_CI_PRESENTATION[pr.ci]" />
      <GcProgrammeReadMark :state="programmeReadState(snapshot, pr)" :question-count="programmeOpenQuestionCount(snapshot, pr.id)" />
      <GcProgrammeRepositoryUnavailable v-if="kindFor(pr) !== null" :pr="pr" />
    </div>
  </GcListRow>
</template>
