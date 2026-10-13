<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcConfirmationDialog from '@/components/molecules/GcConfirmationDialog.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { computed } from 'vue'

import { STACK_COPY } from '@/constants/stacks'
import { STACK_CONFIRMATION_HOOKS, STACK_CONFIRMATION_UI } from '@/constants/stackView'
import { STACK_MODE_COPY } from '@/constants/stackModes'
import type {
  StackSubmissionAction,
  StackSubmissionPreview,
  StackSubmissionReceipt,
  StackSubmissionRemoteTip,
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

function remoteTipLabel(tip: StackSubmissionRemoteTip | undefined): string {
  if (tip === undefined) return STACK_COPY.submissionLeaseMissing
  return tip.kind === 'absent' ? STACK_COPY.submissionLeaseAbsent : tip.oid
}

function leaseFenceTip(branchName: string): StackSubmissionRemoteTip | undefined {
  const push = props.preview?.plannedActions.find((action) => action.kind === 'leasePush' && action.layer.branchName === branchName)
  if (push?.kind === 'leasePush') return push.leaseFence
  const observed = props.preview?.observedRemoteTips.find((entry) => entry.branchName === branchName)
  return observed?.tip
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

</script>

<template>
  <section v-if="preview !== null" data-stack-submission-preview class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
    <GcSectionHeader variant="panel" as="h3" :title="STACK_COPY.submissionPreviewHeading" />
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
            <td class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2" :title="layer.tipOid"><GcOidToken :oid="layer.tipOid" mode="full" /></td>
            <td :data-stack-lease-branch="layer.branchName" class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2">
              <GcOidToken v-if="leaseFenceTip(layer.branchName)?.kind !== undefined && leaseFenceTip(layer.branchName)?.kind !== 'absent'" :oid="remoteTipLabel(leaseFenceTip(layer.branchName))" mode="full" />
              <template v-else>{{ remoteTipLabel(leaseFenceTip(layer.branchName)) }}</template>
            </td>
            <td :data-stack-observed-branch="layer.branchName" class="max-w-32 truncate px-gc-8 py-gc-6 font-mono text-tx2">
              <GcOidToken v-if="preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip?.kind !== undefined && preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip?.kind !== 'absent'" :oid="remoteTipLabel(preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip)" mode="full" />
              <template v-else>{{ remoteTipLabel(preview.observedRemoteTips.find((tip) => tip.branchName === layer.branchName)?.tip) }}</template>
            </td>
            <td class="px-gc-8 py-gc-6 font-mono text-tx2">{{ preview.providerProjection.changeRequestBases.find((base) => base.branchName === layer.branchName)?.targetBranch ?? STACK_MODE_COPY.empty }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <section data-stack-provider-projection class="grid gap-gc-8 text-gc-12">
      <GcSectionHeader variant="eyebrow" as="h4" :title="STACK_MODE_COPY.projection" />
      <div v-if="nativeChains.length > 0" data-stack-native-chains>
        <span class="text-tx3">{{ STACK_MODE_COPY.nativeChains }}</span>
        <p v-for="(chain, index) in nativeChains" :key="index" class="font-mono text-tx">{{ chain.join(STACK_MODE_COPY.chainSeparator) }}</p>
      </div>
      <div v-if="baseChains.length > 0" data-stack-base-chains>
        <span class="text-tx3">{{ STACK_MODE_COPY.baseChains }}</span>
        <p v-for="(chain, index) in baseChains" :key="index" class="font-mono text-tx">{{ chain.join(STACK_MODE_COPY.chainSeparator) }}</p>
      </div>
    </section>
    <div v-if="providerActions.length > 0" data-stack-submission-provider-actions>
      <GcSectionHeader variant="eyebrow" as="h4" :title="STACK_COPY.submissionProviderActions" />
      <ol class="flex flex-col gap-gc-4">
        <li v-for="(action, index) in providerActions" :key="`${action.kind}-${index}`" class="text-gc-12 text-tx">
          {{ actionLabel(action) }}
        </li>
      </ol>
    </div>
    <GcConfirmationDialog
      :busy="busy" :cancel-disabled="busy" button-size="sm"
      :cancel-label="STACK_COPY.submissionCancel"
      :confirm-label="busy ? STACK_COPY.submissionConfirming : STACK_COPY.submissionConfirm"
      :ui="STACK_CONFIRMATION_UI.submission" :hooks="STACK_CONFIRMATION_HOOKS.submission" @confirm="$emit('confirm')" @cancel="$emit('cancel')"
    />
  </section>

  <section v-if="receipt?.outcome.kind === 'completed'" data-stack-submission-receipt role="status" class="flex flex-col gap-gc-6 border-t border-bd pt-gc-12">
    <p data-stack-submission-completed>{{ STACK_COPY.submissionCompleted }}</p>
  </section>
</template>
