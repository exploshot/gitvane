<script setup lang="ts">
import { computed } from 'vue'

import { STACK_COPY } from '@/constants/stacks'
import type {
  StackSubmissionAction,
  StackSubmissionPreview,
  StackSubmissionReceipt,
  StackSubmissionRemoteTip,
  StackProviderBinding,
} from '@/types/generated/bindings'

const props = defineProps<{
  preview: StackSubmissionPreview | null
  receipt: StackSubmissionReceipt | null
  busy: boolean
}>()

defineEmits<{ confirm: []; cancel: [] }>()

const providerActions = computed(() => props.preview?.plannedActions.filter((action) => action.kind !== 'leasePush') ?? [])

function remoteTipLabel(tip: StackSubmissionRemoteTip | undefined): string {
  if (tip === undefined) return STACK_COPY.submissionLeaseMissing
  return tip.kind === 'absent' ? STACK_COPY.submissionLeaseAbsent : tip.oid
}

function actionLabel(action: StackSubmissionAction): string {
  switch (action.kind) {
    case 'leasePush': return STACK_COPY.submissionActionLeasePush(action.layer.branchName)
    case 'retargetBase': return STACK_COPY.submissionActionRetarget(action.branchName)
    case 'unstackPullRequest': return STACK_COPY.submissionActionUnstack(action.branchName)
    case 'addToNativeStack': return STACK_COPY.submissionActionAdd(action.branchName)
    case 'createNativeStack': return STACK_COPY.submissionActionCreate
  }
}

function inconsistentBindingLabel(binding: StackProviderBinding): string {
  return `${binding.provider} ${binding.remoteRepositoryId}#${binding.changeRequestNumber}`
}
</script>

<template>
  <section v-if="preview !== null" data-stack-submission-preview class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
    <h3 class="text-gc-13 font-semibold text-tx">{{ STACK_COPY.submissionPreviewHeading }}</h3>
    <h4 class="text-gc-12 text-tx2">{{ STACK_COPY.submissionLayerHeading }}</h4>
    <ol data-stack-submission-layers class="flex flex-col gap-gc-4">
      <li v-for="layer in preview.layersBottomToTop" :key="layer.branchName" class="flex flex-col text-gc-12">
        <span class="font-mono text-tx">{{ layer.branchName }}</span>
        <span :data-stack-lease-branch="layer.branchName" class="text-tx2">
          {{ remoteTipLabel(preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip) }}
        </span>
      </li>
    </ol>
    <div v-if="providerActions.length > 0" data-stack-submission-provider-actions>
      <h4 class="text-gc-12 text-tx2">{{ STACK_COPY.submissionProviderActions }}</h4>
      <ol class="flex flex-col gap-gc-4">
        <li v-for="(action, index) in providerActions" :key="`${action.kind}-${index}`" class="text-gc-12 text-tx">
          {{ actionLabel(action) }}
        </li>
      </ol>
    </div>
    <div class="flex gap-gc-8">
      <button data-stack-submission-confirm type="button" :disabled="busy" class="rounded-gc-6 bg-ac px-gc-10 py-gc-6 text-gc-12 text-tx" @click="$emit('confirm')">
        {{ busy ? STACK_COPY.submissionConfirming : STACK_COPY.submissionConfirm }}
      </button>
      <button data-stack-submission-cancel type="button" :disabled="busy" class="rounded-gc-6 border border-bd px-gc-10 py-gc-6 text-gc-12 text-tx2" @click="$emit('cancel')">
        {{ STACK_COPY.submissionCancel }}
      </button>
    </div>
  </section>

  <section v-if="receipt !== null" data-stack-submission-receipt :role="receipt.outcome.kind === 'completed' ? 'status' : 'alert'" class="flex flex-col gap-gc-6 border-t border-bd pt-gc-12">
    <p v-if="receipt.outcome.kind === 'completed'" data-stack-submission-completed>{{ STACK_COPY.submissionCompleted }}</p>
    <template v-else-if="receipt.outcome.kind === 'rejected'">
      <p data-stack-submission-rejected>{{ STACK_COPY.submissionRejected }}</p>
      <template v-if="receipt.outcome.firstRejection.kind === 'leasePush'">
        <p>{{ STACK_COPY.submissionExpected }} {{ remoteTipLabel(receipt.outcome.firstRejection.leaseFence) }}</p>
        <p>{{ STACK_COPY.submissionActual }} {{ remoteTipLabel(receipt.outcome.firstRejection.observedRemoteTip) }}</p>
      </template>
      <template v-else>
        <p>{{ STACK_COPY.submissionExpected }} {{ STACK_COPY.submissionNotApplicable }}</p>
        <p>{{ STACK_COPY.submissionActual }} {{ STACK_COPY.submissionNotApplicable }}</p>
      </template>
      <div v-if="receipt.outcome.inconsistentProviderBindings.length > 0">
        <h4>{{ STACK_COPY.submissionInconsistent }}</h4>
        <ul>
          <li v-for="(binding, index) in receipt.outcome.inconsistentProviderBindings" :key="`${binding.remoteRepositoryId}-${binding.changeRequestNumber}-${index}`">
            {{ inconsistentBindingLabel(binding) }}
          </li>
        </ul>
      </div>
      <div v-if="receipt.outcome.unattemptedActions.length > 0">
        <h4>{{ STACK_COPY.submissionUnattempted }}</h4>
        <ul>
          <li v-for="(action, index) in receipt.outcome.unattemptedActions" :key="`${action.kind}-${index}`">{{ actionLabel(action) }}</li>
        </ul>
      </div>
    </template>
    <template v-else>
      <p data-stack-submission-uncertain>{{ STACK_COPY.submissionUncertain }} {{ STACK_COPY.submissionCheckProvider }}</p>
      <p>{{ STACK_COPY.submissionUnconfirmed }} {{ actionLabel(receipt.outcome.delivery.uncertainAction) }}</p>
    </template>
  </section>
</template>
