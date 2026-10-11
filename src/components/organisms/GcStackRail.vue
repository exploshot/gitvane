<script setup lang="ts">
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStackSectionHeader from '@/components/molecules/GcStackSectionHeader.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStackRecoveryBanner from '@/components/molecules/GcStackRecoveryBanner.vue'
import { STACK_COPY, STACK_LIST_LABEL, STACK_OPERATION_STATE_TONES } from '@/constants/stacks'
import { STACK_VIEW_COPY } from '@/constants/stackView'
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
    <GcIsland as="aside" class="sp-rail">
      <GcStackSectionHeader class="sp-list-head" :label="STACK_VIEW_COPY.stacks" :count="repositoryReady && state.loadState === 'ready' ? visibleStacks.length : null" />
            <nav :aria-label="STACK_LIST_LABEL" data-ui="stacks.list" class="flex flex-col gap-gc-10">
              <GcIsland as="button"
                v-for="candidate in visibleStacks" :key="candidate.id" type="button"
                :data-stack-id="candidate.id" :aria-pressed="candidate.id === stack?.id"
                class="sp-stack-card flex w-full flex-col items-start px-gc-13 py-gc-12 text-left text-gc-12_5"
                :class="candidate.id === stack?.id ? 'is-selected text-tx' : 'text-tx2'"
                @click="emit('selectStack', candidate.id)"
              >
                <span class="sp-card-top"><strong class="truncate">{{ stackTitle(candidate) }}</strong><span class="sp-health-dot" :class="{ 'is-healthy': stackHealth(candidate) === 'healthy', 'is-unavailable': stackHealth(candidate) === 'unavailable' }" :aria-label="stackHealth(candidate) === 'healthy' ? STACK_VIEW_COPY.healthy : undefined" /></span>
                <span v-if="candidate.displayName === null && stackRootLabel(candidate)" data-stack-root class="sp-card-trunk">{{ stackRootLabel(candidate) }}</span>
                <span data-stack-trunk class="sp-card-trunk">{{ STACK_VIEW_COPY.trunkCard(candidate.trunkBranch) }}</span>
                <span class="sp-card-meta"><span class="sp-kind">{{ provenanceLabel(candidate) }}</span><span class="sp-kind">{{ shapeLabel(candidate) }}</span><span>{{ STACK_COPY.nodeCount(candidate.nodes.length) }}</span></span>
                <GcStatusPill v-for="latest in (state.discoveryState === 'available' ? state.operationsByStack[candidate.id] ?? [] : []).slice(0, 1)" :key="latest.id" :tone="STACK_OPERATION_STATE_TONES[latest.state.kind]" :label="operationLabel(latest)" />
              </GcIsland>
            </nav>
      <div v-if="repositoryReady && state.loadState === 'ready' && visibleStacks.length === 0" class="sp-list-empty"><GcIcon name="branch" size="card" class="text-ac" /><strong>{{ STACK_VIEW_COPY.noStacks }}</strong><span>{{ STACK_VIEW_COPY.noStacksDetail }}</span></div>
      <p v-if="repositoryReady && state.loadState === 'ready'" class="sp-list-footer">{{ visibleStacks.length === 0 ? STACK_VIEW_COPY.nativeStackCount(0) : STACK_VIEW_COPY.stackListFooter }}</p>

      <GcStackRecoveryBanner v-if="repositoryReady && state.discoveryState === 'available'"
        :count="state.incompleteOperations.length + state.recoverableOperations.length" @review="emit('reviewRecoveries')" />
            <div v-if="repositoryReady && showRecoveries && state.discoveryState === 'available'" data-ui="stacks.recoveries" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
              <GcSectionLabel :label="STACK_COPY.recoveryBannerHeading" />

              <div v-for="group in recoveries" :key="group.heading" class="flex flex-col gap-gc-4">
                <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ group.heading }}</h3>
                <GcButton unstyled
                  v-for="entry in group.operations" :key="entry.id"
                  type="button" :data-stack-recovery-operation="entry.id"
                  class="text-left text-gc-12 text-tx2 hover:text-tx"
                  :disabled="mutationBusy || !state.stacks.some((candidate) => candidate.id === entry.stackId)"
                  @click="emit('selectRecovery', entry)"
                >
                  {{ entry.stackId }} — {{ operationLabel(entry) }}
                </GcButton>
              </div>
            </div>
    </GcIsland>
</template>

<style scoped>
.sp-card-top, .sp-card-meta { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); width: 100%; }
.sp-list-head { padding: 0 var(--gc-size-5); }
.sp-card-top { font-size: var(--gc-size-13); color: var(--gc-tx); }
.sp-card-trunk { margin: var(--gc-size-8) 0; font: var(--gc-size-10_5) var(--gc-font-mono); color: var(--gc-tx2); }
.sp-card-meta { justify-content: flex-start; gap: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-kind { padding: var(--gc-size-2) var(--gc-size-7); border-radius: var(--gc-size-4); background: var(--gc-elev2); color: var(--gc-tx2); }
.sp-health-dot { width: var(--gc-size-8); height: var(--gc-size-8); flex: none; border-radius: 50%; background: var(--gc-amber); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-running); }
.sp-health-dot.is-healthy { background: var(--gc-green); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-passed); }
.sp-health-dot.is-unavailable { background: var(--gc-tx3); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-elev2); }
.sp-list-footer { margin-top: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-14) var(--gc-size-6) 0; color: var(--gc-tx3); font-size: var(--gc-size-11); line-height: var(--gc-line-description); }
.sp-list-empty { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: var(--gc-size-8); color: var(--gc-tx3); text-align: center; }
.sp-list-empty strong { color: var(--gc-tx2); }
.sp-list-empty span { max-width: var(--gc-size-180); }
.sp-stack-card { --gc-island-border: var(--gc-bd); --gc-island-background: var(--gc-elev); }
.sp-stack-card.is-selected { --gc-island-border: var(--gc-repo-card-border); --gc-island-background: var(--gc-repo-card-active); box-shadow: inset var(--gc-size-3) 0 0 var(--gc-ac); }
.sp-stack-card:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
