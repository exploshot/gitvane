<script setup lang="ts">
import { computed } from 'vue'

import { STACK_COPY } from '@/constants/stacks'
import { STACK_MODE_COPY, STACK_OVERRIDE_REJECTION_LABELS, STACK_UNPROJECTED_LABELS } from '@/constants/stackModes'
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

const selectedBranches = computed(() => new Set(props.preview?.layersBottomToTop.map((layer) => layer.branchName)))
function inScope(branchName: string): boolean {
  return props.preview?.rootBranch === null || selectedBranches.value.has(branchName)
}
const providerActions = computed(() => props.preview?.plannedActions.filter((action) => {
  switch (action.kind) {
    case 'leasePush': return false
    case 'createNativeStack': return action.projectedChain.bottomToTopBranches.length > 0 && action.projectedChain.bottomToTopBranches.every(inScope)
    default: return inScope(action.branchName)
  }
}) ?? [])
const nativeChains = computed(() => props.preview?.providerProjection.nativeChains
  .map((chain) => chain.bottomToTopBranches.filter(inScope)).filter((chain) => chain.length > 0) ?? [])
const baseChains = computed(() => props.preview?.providerProjection.baseChains
  .map((chain) => chain.bottomToTopBranches.filter(inScope)).filter((chain) => chain.length > 0) ?? [])
const unprojectedEdges = computed(() => props.preview?.providerProjection.unprojectedEdges
  .filter((edge) => inScope(edge.childBranch)) ?? [])
const rejectedOverrides = computed(() => props.preview?.providerProjection.rejectedOverrides
  .filter((override) => inScope(override.forkBranch)) ?? [])

function remoteTipLabel(tip: StackSubmissionRemoteTip | undefined): string {
  if (tip === undefined) return STACK_COPY.submissionLeaseMissing
  return tip.kind === 'absent' ? STACK_COPY.submissionLeaseAbsent : tip.oid
}

function leaseFenceLabel(branchName: string): string {
  const push = props.preview?.plannedActions.find((action) => action.kind === 'leasePush' && action.layer.branchName === branchName)
  if (push?.kind === 'leasePush') return remoteTipLabel(push.leaseFence)
  const observed = props.preview?.observedRemoteTips.find((entry) => entry.branchName === branchName)
  return remoteTipLabel(observed?.tip)
}

function actionLabel(action: StackSubmissionAction): string {
  switch (action.kind) {
    case 'leasePush': return STACK_COPY.submissionActionLeasePush(action.layer.branchName)
    case 'createChangeRequest': return STACK_COPY.submissionActionCreateChangeRequest(action.branchName, action.targetBranch)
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
    <div class="overflow-x-auto rounded-gc-6 border border-bd">
      <table class="w-full text-left text-gc-12">
        <thead class="bg-bg2 text-tx3">
          <tr>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.step }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.branch }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.tip }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.lease }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.remoteTip }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.base }}</th>
          </tr>
        </thead>
        <tbody data-stack-submission-layers>
          <tr v-for="(layer, index) in preview.layersBottomToTop" :key="layer.branchName" class="border-t border-bd">
            <td class="px-gc-8 py-gc-6 text-tx3">{{ index + 1 }}</td>
            <td class="px-gc-8 py-gc-6 font-mono text-tx">{{ layer.branchName }}</td>
            <td class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2" :title="layer.tipOid">{{ layer.tipOid }}</td>
            <td :data-stack-lease-branch="layer.branchName" class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2">
              {{ leaseFenceLabel(layer.branchName) }}
            </td>
            <td :data-stack-observed-branch="layer.branchName" class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2">
              {{ remoteTipLabel(preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip) }}
            </td>
            <td class="px-gc-8 py-gc-6 font-mono text-tx2">{{ preview.providerProjection.changeRequestBases.find((base) => base.branchName === layer.branchName)?.targetBranch ?? STACK_MODE_COPY.empty }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <section data-stack-provider-projection class="grid gap-gc-8 text-gc-12">
      <h4 class="font-semibold text-tx2">{{ STACK_MODE_COPY.projection }}</h4>
      <div v-if="nativeChains.length > 0" data-stack-native-chains>
        <span class="text-tx3">{{ STACK_MODE_COPY.nativeChains }}</span>
        <p v-for="(chain, index) in nativeChains" :key="index" class="font-mono text-tx">{{ chain.join(STACK_MODE_COPY.chainSeparator) }}</p>
      </div>
      <div v-if="baseChains.length > 0" data-stack-base-chains>
        <span class="text-tx3">{{ STACK_MODE_COPY.baseChains }}</span>
        <p v-for="(chain, index) in baseChains" :key="index" class="font-mono text-tx">{{ chain.join(STACK_MODE_COPY.chainSeparator) }}</p>
      </div>
      <div v-if="unprojectedEdges.length > 0" data-stack-unprojected-edges>
        <h4 class="text-amber">{{ STACK_MODE_COPY.unprojected }}</h4>
        <table class="w-full text-left">
          <thead class="text-tx3"><tr><th>{{ STACK_MODE_COPY.branch }}</th><th>{{ STACK_MODE_COPY.parent }}</th><th>{{ STACK_MODE_COPY.reason }}</th></tr></thead>
          <tbody><tr v-for="(edge, index) in unprojectedEdges" :key="index" class="border-t border-bd">
            <td class="py-gc-6 font-mono">{{ edge.childBranch }}</td><td class="font-mono">{{ edge.parentBranch }}</td><td class="text-amber">{{ STACK_UNPROJECTED_LABELS[edge.reason] }}</td>
          </tr></tbody>
        </table>
      </div>
      <div v-if="rejectedOverrides.length > 0" data-stack-rejected-overrides>
        <h4 class="text-amber">{{ STACK_MODE_COPY.rejectedOverrides }}</h4>
        <p v-for="(override, index) in rejectedOverrides" :key="index">
          <span class="font-mono">{{ override.forkBranch }}{{ STACK_MODE_COPY.chainSeparator }}{{ override.nativeChildBranch }}</span>
          <span class="text-amber"> · {{ STACK_OVERRIDE_REJECTION_LABELS[override.reason] }}</span>
        </p>
      </div>
    </section>
    <div v-if="providerActions.length > 0" data-stack-submission-provider-actions>
      <h4 class="text-gc-12 text-tx2">{{ STACK_COPY.submissionProviderActions }}</h4>
      <ol class="flex flex-col gap-gc-4">
        <li v-for="(action, index) in providerActions" :key="`${action.kind}-${index}`" class="text-gc-12 text-tx">
          {{ actionLabel(action) }}
        </li>
      </ol>
    </div>
    <div class="flex gap-gc-8">
      <button data-stack-submission-confirm type="button" :disabled="busy" class="rounded-gc-6 bg-ac px-gc-10 py-gc-6 text-gc-12 text-on-accent" @click="$emit('confirm')">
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
