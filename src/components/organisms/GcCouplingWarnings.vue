<script setup lang="ts">
import { ref, watch } from 'vue'
import { commands } from '@/types/generated/bindings'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskNotice } from '@/stores/backgroundTasks'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null; paths: string[]; context: 'review' | 'commit' }>()
const state = ref<'idle' | 'loading' | 'ready' | 'unavailable' | 'error'>('idle')
const failure = ref<string | null>(null)
const selectionLimit = ref<{ selected: number; limit: number } | null>(null)
const tasks = useBackgroundTasksStore()
const notices = ref<BackgroundTaskNotice[]>([])
tasks.observeNotices(() => notices.value, value => value, { flush: 'sync' })
let generation = 0
useStoreStatusTask({ kind: 'component-progress', active: () => state.value === 'loading',
  repoPath: () => props.repoPath, subject: () => COUPLING_COPY.working,
  failure: () => failure.value })

watch(() => [props.repoPath, JSON.stringify(props.paths)] as const, async ([repoPath], previous) => {
  const request = ++generation
  selectionLimit.value = null
  notices.value = []
  if (repoPath === null) { state.value = 'unavailable'; return }
  if (previous?.[0] !== repoPath) { state.value = 'idle'; failure.value = null }
  if (props.paths.length === 0) { state.value = 'idle'; failure.value = null; return }
  if (state.value !== 'unavailable' && state.value !== 'error') state.value = 'loading'
  try {
    const result = await commands.getRepositoryCoupling(repoPath, props.paths)
    if (request !== generation) return
    if (result.status === 'error') {
      failure.value = result.error.message
      state.value = 'error'
      return
    }
    const report = result.data
    if (report.status === 'unavailable' && typeof report.reason === 'object'
      && report.reason !== null && 'selectionLimit' in report.reason) {
      selectionLimit.value = report.reason.selectionLimit
      failure.value = null
      state.value = 'unavailable'
      return
    }
    if (report.status === 'unavailable'
      || !props.paths.every(path => report.observedPaths.includes(path) || report.unobservedPaths.includes(path))) {
      state.value = 'unavailable'
      notices.value = [{ kind: 'warning', start: { kind: 'component-progress', repoPath,
        subject: COUPLING_COPY.working }, message: COUPLING_COPY.unavailable }]
      return
    }
    failure.value = null
    const observed: BackgroundTaskNotice[] = report.missing.map(warning => ({
      kind: 'warning', start: { kind: 'component-progress', repoPath, subject: COUPLING_COPY.working,
        identityKey: JSON.stringify([warning.path, warning.companion]) },
      message: props.context === 'review' ? COUPLING_COPY.reviewWarning(warning.path, warning.companion)
        : COUPLING_COPY.commitWarning(warning.path, warning.companion),
    }))
    if (report.unobservedPaths.length > 0) observed.push({ kind: 'warning', start: {
      kind: 'component-progress', repoPath, subject: COUPLING_COPY.working,
      identityKey: props.context, detail: report.unobservedPaths.join('\n'),
    }, message: COUPLING_COPY.unobservedPaths(report.unobservedPaths.length) })
    notices.value = observed
    state.value = 'ready'
  } catch (reason: unknown) {
    if (request === generation) { failure.value = errorMessage(reason, COUPLING_COPY.unavailable); state.value = 'error' }
  }
}, { immediate: true })
</script>

<template>
  <p v-if="selectionLimit !== null" class="p-gc-12 text-tx3" role="status" data-ui="coupling-selection-unavailable">
    {{ COUPLING_COPY.selectionLimit(selectionLimit.selected, selectionLimit.limit) }}
  </p>
  <slot />
</template>
