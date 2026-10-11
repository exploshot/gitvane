<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, ref, watch } from 'vue'
import { commands, type CouplingRelation } from '@/types/generated/bindings'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null; paths: string[]; context: 'review' | 'commit' }>()
const state = ref<'idle' | 'loading' | 'ready' | 'unavailable' | 'error'>('idle')
const failure = ref<string | null>(null)
const warnings = ref<CouplingRelation[]>([])
const observedPaths = ref<string[]>([])
const unobservedPaths = ref<string[]>([])
const displayState = computed(() => {
  if (state.value !== 'ready' || unobservedPaths.value.length === 0) return state.value
  return observedPaths.value.length > 0 ? 'partial' : 'unobserved'
})
let generation = 0
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value === 'loading',
  repoPath: () => props.repoPath, subject: () => COUPLING_COPY.working })

watch(() => [props.repoPath, JSON.stringify(props.paths)] as const, async ([repoPath], previous) => {
  const request = ++generation
  warnings.value = []
  observedPaths.value = []
  unobservedPaths.value = []
  if (repoPath === null) { state.value = 'unavailable'; return }
  if (previous?.[0] !== repoPath) { state.value = 'idle'; failure.value = null }
  if (props.paths.length === 0) return
  if (state.value !== 'unavailable' && state.value !== 'error') state.value = 'loading'
  try {
    const result = await commands.getRepositoryCoupling(repoPath, props.paths)
    if (request !== generation) return
    if (result.status === 'error') {
      state.value = 'error'
      failure.value = result.error.message
      return
    }
    const report = result.data
    if (report.status === 'unavailable'
      || !props.paths.every(path => report.observedPaths.includes(path) || report.unobservedPaths.includes(path))) {
      state.value = 'unavailable'
      return
    }
    failure.value = null
    warnings.value = report.missing
    observedPaths.value = report.observedPaths
    unobservedPaths.value = report.unobservedPaths
    state.value = 'ready'
  } catch (reason: unknown) {
    if (request === generation) { state.value = 'error'; failure.value = errorMessage(reason, COUPLING_COPY.unavailable) }
  }
}, { immediate: true })
</script>

<template>
  <section v-if="state === 'ready' && (warnings.length > 0 || unobservedPaths.length > 0) || state === 'unavailable' || state === 'error'"
    data-ui="coupling" :data-state="displayState" :aria-label="COUPLING_COPY.working">
    <p v-if="state === 'unavailable'">{{ COUPLING_COPY.unavailable }}</p>
    <GcMessageRelay v-if="state === 'error'" :message="failure" />
    <ul v-if="warnings.length > 0">
      <li v-for="warning in warnings" :key="`${warning.path}\u0000${warning.companion}`">
        {{ context === 'review'
          ? COUPLING_COPY.reviewWarning(warning.path, warning.companion)
          : COUPLING_COPY.commitWarning(warning.path, warning.companion) }}
      </li>
    </ul>
    <p v-for="path in unobservedPaths" :key="path">{{ COUPLING_COPY.unobservedPath(path) }}</p>
  </section>
</template>
