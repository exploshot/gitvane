<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, watch } from 'vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import { STACK_REVIEW_COPY as copy } from '@/constants/stackReview'
import { stackReviewParents, useStackReviewStore } from '@/stores/stackReview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
const props = defineProps<{ id: string; disabled: boolean }>()
const stacks = useStackReviewStore()
const state = computed(() => stacks.records[props.id])
const backgroundTasks = useBackgroundTasksStore()
watch(() => state.value?.navigation?.join?.gateOpen, open => {
  if (open === false) backgroundTasks.warn({ kind: 'component-progress',
    subject: copy.title, identityKey: props.id }, copy.gateClosed)
})
const groups = computed(() => state.value?.navigation ? [
  { label: copy.parents, links: stackReviewParents(state.value.navigation) },
  { label: copy.children, links: state.value.navigation.children },
] : [])
</script>
<template>
  <nav :aria-label="copy.title" :aria-busy="state?.busy" class="stack-review">
    <GcMenuItem :disabled="disabled || state?.busy" @click="stacks.discover(id)">{{ copy.discover }}</GcMenuItem>

    <template v-if="state && !state.busy && !state.error && !state.navigation">
      <GcEmptyState v-if="state.choices.length === 0" icon="branch" :line="copy.empty" />
      <div v-else :aria-label="copy.choose">
        <GcMenuItem v-for="stack in state.choices" :key="stack.id" :disabled="disabled"
          @click="stacks.associate(id, stack.id)">{{ stack.id }} · {{ stack.trunkBranch }} · {{ state.repoPath }}</GcMenuItem>
      </div>
    </template>
    <template v-if="state?.navigation">
      <strong>{{ copy.layer(state.navigation.position.index, state.navigation.position.count) }}</strong>
      <p v-if="state.navigation.join?.gateOpen" role="status">{{ copy.gateOpen }}</p>
      <div v-for="group in groups" :key="group.label">
        <span>{{ group.label }}</span>
        <GcMenuItem v-for="link in group.links" :key="link.branchName"
          :disabled="disabled || state.busy || stacks.target(id, link.branchName) === null"
          @click="stacks.navigate(id, link.branchName)">
          {{ link.branchName }}
          <template v-if="stacks.target(id, link.branchName)"> #{{ link.changeRequestNumber }} · {{ stacks.target(id, link.branchName)?.providerBinding?.state }}</template>
          <template v-else> · {{ copy.unbound }}</template>
        </GcMenuItem>
      </div>
    </template>
  </nav>
</template>
<style scoped>
.stack-review { display: flex; flex-direction: column; gap: var(--gc-size-2); }
.stack-review > p, .stack-review > strong, .stack-review span { padding: var(--gc-size-4) var(--gc-size-8); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.stack-review > div { display: flex; flex-direction: column; gap: var(--gc-size-2); }
</style>
