<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcRadio from '@/components/atoms/GcRadio.vue'
import { computed, useId, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  consequenceBlockerSentence,
  consequenceSections,
  DESTRUCTIVE_CONFIRMATION_COPY,
  destructiveOperationDescription,
  destructiveOperationTitle,
  LOCAL_MERGE_CONFIRMATION_COPY,
  LOCAL_DELETE_COPY,
  MAINLINE_PICKER_MINIMUM,
  REMOTE_DELETE_COPY,
} from '@/constants/destructiveConfirmation'
import type { ConfirmationOperation, DestructiveConfirmationFailure, MainlineCandidate } from '@/constants/destructiveConfirmation'
import type { OperationConsequence } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const props = defineProps<{
  operation: ConfirmationOperation
  consequence: OperationConsequence | null
  mainlineCandidates: readonly MainlineCandidate[]
  selectedMainlineIndex: number | null
  error: DestructiveConfirmationFailure | null
  pending: boolean
}>()
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
const emit = defineEmits<{ cancel: []; 'update:selectedMainlineIndex': [index: number]; confirm: [] }>()

const mainlineName = `gc-destructive-mainline-${useId()}`
const title = computed(() => {
  if (props.operation.kind === 'deleteRemoteBranch') return REMOTE_DELETE_COPY.title
  if (props.operation.kind === 'deleteLocalBranch') return LOCAL_DELETE_COPY.title
  if (props.operation.kind === 'mergeLocalPullRequest') return LOCAL_MERGE_CONFIRMATION_COPY.title
  return destructiveOperationTitle(props.operation)
})
const description = computed(() => {
  if (props.operation.kind === 'deleteRemoteBranch') return REMOTE_DELETE_COPY.description(props.operation.remoteName, props.operation.branchName, props.operation.expectedRemoteOid)
  if (props.operation.kind === 'deleteLocalBranch') return LOCAL_DELETE_COPY.description(props.operation.branchName)
  if (props.operation.kind === 'mergeLocalPullRequest') return LOCAL_MERGE_CONFIRMATION_COPY.description(props.operation.strategy, props.operation.targetBranch)
  return destructiveOperationDescription(props.operation)
})
const sections = computed(() => props.consequence === null ? [] : consequenceSections(props.consequence))
const blockers = computed(() => props.consequence === null ? [] : props.consequence.blockers.map(consequenceBlockerSentence))
const truncated = computed(() => props.consequence !== null && props.consequence.truncated)
const showMainlinePicker = computed(() => props.mainlineCandidates.length >= MAINLINE_PICKER_MINIMUM)
const confirmDisabled = computed(() => props.pending || (!['deleteRemoteBranch', 'deleteLocalBranch', 'mergeLocalPullRequest'].includes(props.operation.kind) && (props.consequence === null || props.consequence.blockers.length > 0)))
watch([() => props.operation, () => props.consequence], () => {
  backgroundTasks.warn({ kind: 'component-progress', subject: title.value,
    identityKey: props.operation.kind }, DESTRUCTIVE_CONFIRMATION_COPY.warning)
  if (props.operation.kind === 'deleteLocalBranch' && !props.operation.merged) backgroundTasks.warn({
    kind: 'component-progress', subject: title.value, identityKey: props.operation.branchName,
  }, LOCAL_DELETE_COPY.unmerged(props.operation.branchName))
  if (truncated.value) backgroundTasks.warn({ kind: 'component-progress', subject: title.value,
    identityKey: 'truncated' }, DESTRUCTIVE_CONFIRMATION_COPY.truncated)
  for (const [index, blocker] of blockers.value.entries()) backgroundTasks.warn({
    kind: 'component-progress', subject: title.value, identityKey: JSON.stringify([props.operation.kind, index]),
  }, blocker)
}, { immediate: true })
watch(() => props.error, failure => {
  if (failure !== null && failure.alreadyPublished !== true) messages.add({ key: `destructive-confirmation:${props.operation.kind}:${failure.code}`,
    severity: 'error', source: title.value, text: failure.message })
}, { immediate: true })
</script>

<template>
  <GcModal open role="alertdialog" :title="title" @close="emit('cancel')">
    <div class="flex flex-col gap-gc-8">
      <p data-ui="destructive-confirmation.description" class="text-gc-13 text-tx">{{ description }}</p>
      
      <p v-if="pending" role="status" data-ui="destructive-confirmation.pending" class="text-gc-11 text-tx2">{{ DESTRUCTIVE_CONFIRMATION_COPY.pending }}</p>

      <fieldset v-if="showMainlinePicker" data-ui="destructive-confirmation.mainline" class="flex flex-col gap-gc-4">
        <legend class="text-gc-11 text-tx2">{{ DESTRUCTIVE_CONFIRMATION_COPY.mainlineLegend }}</legend>
        <GcFormField v-for="candidate in mainlineCandidates" :key="candidate.index" class="flex min-w-0 items-center gap-gc-6 text-gc-12 text-tx" :label="DESTRUCTIVE_CONFIRMATION_COPY.mainlineOption(candidate.index, candidate.oid, candidate.summary)" inline>
          <GcRadio
            data-ui="destructive-confirmation.mainline-option"
            :name="mainlineName"
            :value="candidate.index"
            :checked="candidate.index === selectedMainlineIndex"
            @change="emit('update:selectedMainlineIndex', candidate.index)"
          />
          
        </GcFormField>
      </fieldset>

      <section v-for="section in sections" :key="section.key" :data-ui="`destructive-confirmation.${section.key}`" class="flex flex-col gap-gc-4">
        <GcSectionHeader variant="eyebrow" as="h3" :title="section.label" />
        <ul class="flex flex-col gap-gc-2">
          <li v-for="(entry, index) in section.entries" :key="index" data-ui="destructive-confirmation.entry" class="min-w-0 truncate font-mono text-gc-11 text-tx">{{ entry }}</li>
        </ul>
      </section>



    </div>
    <template #actions>
      <GcButton autofocus data-ui="destructive-confirmation.cancel" @click="emit('cancel')">{{ DESTRUCTIVE_CONFIRMATION_COPY.cancel }}</GcButton>
      <GcButton variant="primary" :disabled="confirmDisabled" data-ui="destructive-confirmation.confirm" @click="emit('confirm')">{{ DESTRUCTIVE_CONFIRMATION_COPY.confirm }}</GcButton>
    </template>
  </GcModal>
</template>
