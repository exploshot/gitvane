<script setup lang="ts">
import { computed } from 'vue'

import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { diffFilePath } from '@/composables/useDiffStats'
import { DIFF_COPY } from '@/constants/diff'
import { LOCAL_PULL_REQUEST_COPY as copy } from '@/constants/localPullRequests'
import type { LocalReviewState } from '@/stores/localPullRequests'

const props = defineProps<{ review: LocalReviewState }>()
const selectedFile = computed(() => props.review.files.find((file) => diffFilePath(file) === props.review.selectedPath)
  ?? props.review.files[0] ?? null)
const selectedPath = computed(() => selectedFile.value === null ? null : diffFilePath(selectedFile.value))

function selectFile(event: Event): void {
  if (event.target instanceof HTMLSelectElement) props.review.selectedPath = event.target.value
}
</script>

<template>
  <section class="local-review">
    <nav class="local-review-tabs" :aria-label="copy.title">
      <button type="button" :class="{ active: review.section === 'files' }" @click="review.section = 'files'">
        {{ copy.files }} ({{ review.files.length }})
      </button>
      <button type="button" :class="{ active: review.section === 'comments' }" @click="review.section = 'comments'">
        {{ copy.comments }}
      </button>
      <button type="button" :class="{ active: review.section === 'checks' }" @click="review.section = 'checks'">
        {{ copy.checks }}
      </button>
    </nav>
    <div v-if="review.section === 'files'" class="local-review-files" data-ui="local-review.files">
      <p v-if="review.files.length === 0" class="local-review-empty">{{ DIFF_COPY.empty }}</p>
      <template v-else>
        <label class="local-review-selector">
          {{ copy.files }}
          <select :value="selectedPath" @change="selectFile">
            <option v-for="file in review.files" :key="diffFilePath(file) ?? ''" :value="diffFilePath(file) ?? ''">
              {{ diffFilePath(file) }}
            </option>
          </select>
        </label>
        <article v-if="selectedFile" class="local-review-diff">
          <GcDiffFileHeader :file="selectedFile" />
          <p v-if="selectedFile.binary" class="local-review-empty">{{ DIFF_COPY.binary }}</p>
          <p v-else-if="selectedFile.hunks.length === 0" class="local-review-empty">{{ DIFF_COPY.noHunks }}</p>
          <GcVirtualDiff v-else :key="selectedPath ?? ''" :hunks="selectedFile.hunks" :context-key="selectedPath ?? ''" bounded />
        </article>
      </template>
    </div>
    <div v-else-if="review.section === 'comments'" class="local-review-unavailable" data-ui="local-review.comments-unavailable">
      <strong>{{ copy.commentsUnavailable }}</strong>
      <p>{{ copy.commentsIntegration }}</p>
    </div>
    <div v-else class="local-review-unavailable" data-ui="local-review.checks-unavailable">
      <strong>{{ copy.checksUnavailable }}</strong>
      <p>{{ copy.checksIntegration }}</p>
    </div>
  </section>
</template>

<style scoped>
.local-review { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow: hidden; }
.local-review-tabs { display: flex; flex: none; gap: var(--gc-size-14); padding-inline: var(--gc-size-12); border-block: var(--gc-size-1) solid var(--gc-bd); }
.local-review-tabs button { padding: var(--gc-size-8) 0; color: var(--gc-tx3); font-size: var(--gc-size-12); border-bottom: var(--gc-size-2) solid transparent; }
.local-review-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.local-review-files { display: flex; min-height: 0; flex: 1; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-8); }
.local-review-selector { display: flex; align-items: center; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.local-review-selector select { min-width: 0; flex: 1; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); padding: var(--gc-size-6); color: var(--gc-tx); font-family: var(--gc-font-mono); }
.local-review-diff { min-height: 0; flex: 1; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.local-review-empty, .local-review-unavailable { padding: var(--gc-size-24); color: var(--gc-tx3); font-size: var(--gc-size-13); }
.local-review-unavailable { display: grid; gap: var(--gc-size-6); }
.local-review-unavailable strong { color: var(--gc-tx2); }
</style>
