<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { RELEASE_COPY, RELEASE_EXPORT_FILENAME, RELEASE_EXPORT_MIME } from '@/constants/releases'
import { commands } from '@/types/generated/bindings'
import type { ChangelogReport } from '@/types/generated/bindings'

const props = defineProps<{ open: boolean; repoPath: string | null; tags: string[] }>()
const emit = defineEmits<{ close: [] }>()

type ReleaseState = 'idle' | 'loading' | 'ready' | 'unavailable'

const state = ref<ReleaseState>('idle')
const report = ref<ChangelogReport | null>(null)
const error = ref<string | null>(null)
const actionError = ref<string | null>(null)
const fromRef = ref('')
const toRef = ref('')
const tagCollator = new Intl.Collator(undefined, { numeric: true })
const VERSION_TAG = /^v?(\d+(?:\.\d+)*)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/
const MISSING_VERSION_PART = '0'

function compareTagNames(left: string, right: string): number {
  const leftVersion = VERSION_TAG.exec(left)
  const rightVersion = VERSION_TAG.exec(right)
  if (leftVersion === null || rightVersion === null) return tagCollator.compare(left, right)

  const leftParts = leftVersion[1].split('.')
  const rightParts = rightVersion[1].split('.')
  for (let index = 0; index < Math.max(leftParts.length, rightParts.length); index += 1) {
    const order = tagCollator.compare(leftParts[index] ?? MISSING_VERSION_PART, rightParts[index] ?? MISSING_VERSION_PART)
    if (order !== 0) return order
  }

  if (leftVersion[2] === undefined && rightVersion[2] !== undefined) return 1
  if (leftVersion[2] !== undefined && rightVersion[2] === undefined) return -1
  return tagCollator.compare(left, right)
}

const tagNames = computed(() => [...new Set(props.tags)].sort(compareTagNames))
let generation = 0

useBackgroundStatusTask({
  kind: 'component-progress',
  active: () => state.value === 'loading',
  repoPath: () => props.repoPath,
  subject: () => RELEASE_COPY.progress,
  identityKey: () => `${fromRef.value}..${toRef.value}`,
})
const backgroundTasks = useBackgroundTasksStore()
backgroundTasks.observeNotices(() => error.value, message => message === null ? [] : [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: props.repoPath,
    subject: RELEASE_COPY.progress, identityKey: `${fromRef.value}..${toRef.value}` }, message,
}])

watch(() => [props.open, props.repoPath, ...tagNames.value], () => {
  generation += 1
  state.value = props.repoPath === null ? 'unavailable' : 'idle'
  report.value = null
  error.value = props.repoPath === null ? RELEASE_COPY.unavailable : null
  actionError.value = null
  fromRef.value = tagNames.value.at(-2) ?? ''
  toRef.value = tagNames.value.at(-1) ?? ''
}, { immediate: true })

watch([fromRef, toRef], () => {
  generation += 1
  state.value = props.repoPath === null ? 'unavailable' : 'idle'
  report.value = null
  error.value = props.repoPath === null ? RELEASE_COPY.unavailable : null
  actionError.value = null
})

async function load(): Promise<void> {
  const path = props.repoPath
  if (path === null || tagNames.value.length < 2) {
    state.value = 'unavailable'
    error.value = path === null ? RELEASE_COPY.unavailable : RELEASE_COPY.noTags
    return
  }
  if (fromRef.value === toRef.value || !tagNames.value.includes(fromRef.value) || !tagNames.value.includes(toRef.value)) {
    state.value = 'unavailable'
    error.value = RELEASE_COPY.selectDifferent
    return
  }
  const request = ++generation
  const from = fromRef.value
  const to = toRef.value
  state.value = 'loading'
  report.value = null
  error.value = null
  actionError.value = null
  try {
    const result = await commands.getChangelog(path, from, to)
    if (request !== generation || !props.open) return
    if (result.status === 'error' || result.data.fromRef !== from || result.data.toRef !== to) {
      state.value = 'unavailable'
      error.value = RELEASE_COPY.unavailable
      return
    }
    report.value = result.data
    state.value = 'ready'
  } catch {
    if (request !== generation || !props.open) return
    state.value = 'unavailable'
    error.value = RELEASE_COPY.unavailable
  }
}

async function copyMarkdown(): Promise<void> {
  if (report.value === null) return
  try {
    await navigator.clipboard.writeText(report.value.markdown)
    actionError.value = null
  } catch {
    actionError.value = RELEASE_COPY.copyUnavailable
  }
}

function exportMarkdown(): void {
  if (report.value === null) return
  try {
    const url = URL.createObjectURL(new Blob([report.value.markdown], { type: RELEASE_EXPORT_MIME }))
    const anchor = document.createElement('a')
    anchor.href = url
    anchor.download = RELEASE_EXPORT_FILENAME
    anchor.click()
    URL.revokeObjectURL(url)
    actionError.value = null
  } catch {
    actionError.value = RELEASE_COPY.exportUnavailable
  }
}
</script>

<template>
  <GcModal :open="open" :title="RELEASE_COPY.title" @close="emit('close')">
    <div data-ui="release-view" class="flex w-gc-420 max-w-full flex-col gap-gc-12">
      <form class="flex flex-wrap items-end gap-gc-8" @submit.prevent="load">
        <GcFormField class="flex flex-1 flex-col gap-gc-4" :label="RELEASE_COPY.from">
          <GcSelect v-model="fromRef" data-ui="release-from" surface="raised" class="p-gc-6">
            <option v-for="tag in tagNames" :key="tag" :value="tag">{{ tag }}</option>
          </GcSelect>
        </GcFormField>
        <GcFormField class="flex flex-1 flex-col gap-gc-4" :label="RELEASE_COPY.to">
          <GcSelect v-model="toRef" data-ui="release-to" surface="raised" class="p-gc-6">
            <option v-for="tag in tagNames" :key="tag" :value="tag">{{ tag }}</option>
          </GcSelect>
        </GcFormField>
        <GcButton data-ui="release-load" :disabled="repoPath === null || tagNames.length < 2 || state === 'loading'" @click="load">{{ RELEASE_COPY.load }}</GcButton>
      </form>
      <GcEmptyState v-if="tagNames.length < 2" data-ui="release-no-tags" icon="warning" :line="RELEASE_COPY.noTags" />

      <template v-if="state === 'ready' && report !== null">
        <GcEmptyState v-if="report.groups.length === 0" data-ui="release-empty" icon="clock" :line="RELEASE_COPY.empty" />
        <section v-if="report.breakingChanges.length > 0" data-ui="release-breaking">
          <GcSectionHeader variant="eyebrow" as="h3" :title="RELEASE_COPY.breaking" />
          <ul class="list-disc pl-gc-16"><li v-for="entry in report.breakingChanges" :key="entry.oid">{{ entry.subject }}</li></ul>
        </section>
        <section v-for="group in report.groups" :key="`${group.kind}:${group.scope ?? ''}`" data-ui="release-group">
          <GcSectionHeader variant="eyebrow" as="h3" :title="RELEASE_COPY.groupTitle(group.kind, group.scope)" />
          <ul class="list-disc pl-gc-16"><li v-for="entry in group.commits" :key="entry.oid">
            {{ entry.subject }} <span v-if="entry.ticketKeys.length > 0">(<template v-for="(key, index) in entry.ticketKeys" :key="key"><template v-if="index > 0">, </template><GcIssueText :text="key" /></template>)</span>
          </li></ul>
        </section>
      </template>
    </div>
    <template v-if="state === 'ready' && report !== null" #actions>
      <GcButton data-ui="release-copy" @click="copyMarkdown">{{ RELEASE_COPY.copy }}</GcButton>
      <GcButton variant="primary" data-ui="release-export" @click="exportMarkdown">{{ RELEASE_COPY.export }}</GcButton>
    </template>
  </GcModal>
</template>
