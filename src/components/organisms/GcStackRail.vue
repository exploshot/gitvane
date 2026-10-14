<script setup lang="ts">
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSkeleton from '@/components/molecules/GcSkeleton.vue'
import GcStackRecoveryBanner from '@/components/molecules/GcStackRecoveryBanner.vue'
import { STACK_COPY, STACK_LIST_LABEL, STACK_OPERATION_STATE_TONES } from '@/constants/stacks'
import { STACK_COLUMN_HEADER_CLASSES, STACK_LOADING_SKELETON_LINES, STACK_VIEW_COPY } from '@/constants/stackView'
import { stackRootLabel } from '@/composables/useStackPlan'
import type { useStackPanel } from '@/composables/useStackPanel'
import type { StackOperation } from '@/types/generated/bindings'

type Panel = ReturnType<typeof useStackPanel>
defineProps<{
  repositoryReady: boolean
  state: Panel['state']['value']
  stack: Panel['stack']['value']
  visibleStacks: Panel['visibleStacks']['value']
  showRecoveries: boolean
  recoveries: Panel['recoveries']['value']
  mutationBusy: boolean
  stackTitle: Panel['stackTitle']
  stackHealth: Panel['stackHealth']
  shapeLabel: Panel['shapeLabel']
  provenanceLabel: Panel['provenanceLabel']
  operationLabel: Panel['operationLabel']
}>()
const emit = defineEmits<{
  selectStack: [stackId: string]
  selectRecovery: [operation: StackOperation]
  reviewRecoveries: []
}>()
</script>

<template>
    <GcSurface variant="island" as="aside" class="sp-rail">
      <GcSectionHeader variant="eyebrow" class="sp-list-head" :class="STACK_COLUMN_HEADER_CLASSES" :title="STACK_VIEW_COPY.stacks" :count="repositoryReady && state.loadState === 'ready' ? visibleStacks.length : null" />
            <nav :aria-label="STACK_LIST_LABEL" data-ui="stacks.list" class="flex flex-col gap-gc-10">
              <GcSurface variant="island" as="button"
                v-for="candidate in visibleStacks" :key="candidate.id" type="button"
                :data-stack-id="candidate.id" :aria-pressed="candidate.id === stack?.id"
                class="sp-stack-card flex w-full flex-col items-start px-gc-13 py-gc-12 text-left text-gc-12_5"
                :class="candidate.id === stack?.id ? 'is-selected text-tx' : 'text-tx2'"
                @click="emit('selectStack', candidate.id)"
              >
                <span class="sp-card-top"><strong class="truncate">{{ stackTitle(candidate) }}</strong><span class="sp-health-dot" :class="{ 'is-healthy': stackHealth(candidate) === 'healthy', 'is-unavailable': stackHealth(candidate) === 'unavailable' }" :aria-label="stackHealth(candidate) === 'healthy' ? STACK_VIEW_COPY.healthy : stackHealth(candidate) === 'unavailable' ? STACK_VIEW_COPY.healthUnavailable : STACK_VIEW_COPY.needsAttention" /></span>
                <span v-if="candidate.displayName === null && stackRootLabel(candidate)" data-stack-root class="sp-card-trunk">{{ stackRootLabel(candidate) }}</span>
                <span data-stack-trunk class="sp-card-trunk">{{ STACK_VIEW_COPY.trunkCard(candidate.trunkBranch) }}</span>
                <span class="sp-card-meta"><GcStatusPill tone="neutral" :label="provenanceLabel(candidate)" /><GcStatusPill tone="neutral" :label="shapeLabel(candidate)" /><GcCountBadge :count="STACK_COPY.nodeCount(candidate.nodes.length)" /></span>
                <GcStatusPill v-for="latest in (state.discoveryState === 'available' ? state.operationsByStack[candidate.id] ?? [] : []).slice(0, 1)" :key="latest.id" :tone="STACK_OPERATION_STATE_TONES[latest.state.kind]" :label="operationLabel(latest)" />
              </GcSurface>
            </nav>
      <GcSkeleton v-if="repositoryReady && state.loadState === 'loading'" data-stack-list-loading :label="STACK_COPY.loading" :lines="STACK_LOADING_SKELETON_LINES" />
      <GcEmptyState v-if="repositoryReady && state.loadState === 'ready' && visibleStacks.length === 0" data-stack-list-empty layout="stage" icon="branch" :line="STACK_VIEW_COPY.noStacks" :detail="STACK_VIEW_COPY.noStacksDetail" />
      <slot />
      <p v-if="repositoryReady && state.loadState === 'ready'" class="sp-list-footer">{{ visibleStacks.length === 0 ? STACK_VIEW_COPY.nativeStackCount(0) : STACK_VIEW_COPY.stackListFooter }}</p>

      <GcStackRecoveryBanner v-if="repositoryReady && state.discoveryState === 'available'"
        :count="state.incompleteOperations.length + state.recoverableOperations.length" @review="emit('reviewRecoveries')" />
            <div v-if="repositoryReady && showRecoveries && state.discoveryState === 'available'" data-ui="stacks.recoveries" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
              <GcSectionHeader variant="eyebrow" as="h2" :title="STACK_COPY.recoveryBannerHeading" />

              <div v-for="group in recoveries" :key="group.heading" class="flex flex-col gap-gc-4">
                <GcSectionHeader variant="eyebrow" as="h3" :title="group.heading" />
                <GcListRow :full-title="entry.stackId"
                  v-for="entry in group.operations" :key="entry.id"
                  :data-stack-recovery-operation="entry.id" density="compact"
                  :disabled="mutationBusy || !state.stacks.some((candidate) => candidate.id === entry.stackId)"
                  @click="emit('selectRecovery', entry)"
                >
                  <template #title>{{ entry.stackId }}</template>
                  <template #meta>{{ operationLabel(entry) }}</template>
                </GcListRow>
              </div>
            </div>
    </GcSurface>
</template>

<style scoped>
.sp-card-top, .sp-card-meta { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); width: 100%; }
.sp-rail nav { padding: var(--gc-size-12); }
.sp-card-top { font-size: var(--gc-size-13); color: var(--gc-tx); }
.sp-card-trunk { margin: var(--gc-size-8) 0; font: var(--gc-size-10_5) var(--gc-font-mono); color: var(--gc-tx2); }
.sp-card-meta { justify-content: flex-start; gap: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-health-dot { width: var(--gc-size-8); height: var(--gc-size-8); flex: none; border-radius: 50%; background: var(--gc-amber); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-running); }
.sp-health-dot.is-healthy { background: var(--gc-green); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-passed); }
.sp-health-dot.is-unavailable { background: var(--gc-tx3); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-elev2); }
.sp-list-footer { margin-top: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-14) var(--gc-size-16); color: var(--gc-tx3); font-size: var(--gc-size-11); line-height: var(--gc-line-description); }
.sp-stack-card { --gc-island-border: var(--gc-bd); --gc-island-background: var(--gc-elev); }
.sp-stack-card.is-selected { --gc-island-border: var(--gc-repo-card-border); --gc-island-background: var(--gc-repo-card-active); box-shadow: inset var(--gc-size-3) 0 0 var(--gc-ac); }
.sp-stack-card:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
