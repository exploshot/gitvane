<script setup lang="ts">
import { computed, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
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
    <GcButton :disabled="disabled || state?.busy" @click="stacks.discover(id)">{{ copy.discover }}</GcButton>

    <template v-if="state && !state.busy && !state.error && !state.navigation">
      <p v-if="state.choices.length === 0">{{ copy.empty }}</p>
      <div v-else :aria-label="copy.choose">
        <GcButton v-for="stack in state.choices" :key="stack.id" :disabled="disabled"
          @click="stacks.associate(id, stack.id)">{{ stack.id }} · {{ stack.trunkBranch }} · {{ state.repoPath }}</GcButton>
      </div>
    </template>
    <template v-if="state?.navigation">
      <strong>{{ copy.layer(state.navigation.position.index, state.navigation.position.count) }}</strong>
      <p v-if="state.navigation.join?.gateOpen" role="status">{{ copy.gateOpen }}</p>
      <div v-for="group in groups" :key="group.label">
        <span>{{ group.label }}</span>
        <GcButton v-for="link in group.links" :key="link.branchName"
          :disabled="disabled || state.busy || stacks.target(id, link.branchName) === null"
          @click="stacks.navigate(id, link.branchName)">
          {{ link.branchName }}
          <template v-if="stacks.target(id, link.branchName)"> #{{ link.changeRequestNumber }} · {{ stacks.target(id, link.branchName)?.providerBinding?.state }}</template>
          <template v-else> · {{ copy.unbound }}</template>
        </GcButton>
      </div>
    </template>
  </nav>
</template>
<style scoped>
.stack-review { display: flex; align-items: center; align-self: flex-start; flex-wrap: wrap; gap: var(--gc-size-8); padding: var(--gc-size-6) 0; }
.stack-review > div { display: flex; align-items: center; gap: var(--gc-size-8); flex-wrap: wrap; }
</style>
