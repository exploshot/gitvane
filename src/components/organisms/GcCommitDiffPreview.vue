<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, ref } from 'vue'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import GcDependencyDiffInsights from '@/components/organisms/GcDependencyDiffInsights.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcImageComparison from '@/components/organisms/GcImageComparisonLoader.vue'
import GcDiffLayoutSetting from '@/components/organisms/GcDiffLayoutSetting.vue'
import { DIFF_COPY } from '@/constants/diff'
import { isPreviewableImageDiff } from '@/constants/imageDiff'
import type { DiffFile, DiffTarget } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; path: string; repoPath?: string | null; target?: DiffTarget; scrollContainer?: HTMLElement | null }>()
const unsupportedImageFile = ref<DiffFile | null>(null)
const dependencyContext = computed<DependencyDiffContext>(() => {
  const target = props.target ?? props.file.context?.target
  return {
    repoPath: props.repoPath ?? null, reviewTabId: null,
    headRevision: target?.kind === 'treeToTree' || target?.kind === 'emptyTreeToTree' ? target.newSha : null,
    baseRevision: target?.kind === 'treeToTree' ? target.oldSha : null,
    path: props.path, hunks: props.file.hunks, surface: 'history',
  }
})
</script>

<template>
  <section class="relative mx-gc-14 mb-gc-20 mt-gc-6 overflow-hidden rounded-gc-9 bg-diff-surface">
    <header class="flex items-center gap-gc-8 bg-elev px-gc-12 py-gc-8">
      <GcIcon
        name="file"
        size="status"
        class="text-tx3"
      />
      <span
        :title="path"
        class="min-w-0 flex-1 truncate font-mono text-gc-11 text-tx2"
      >
        {{ path }}
      </span>
      <GcDiffLayoutSetting />
    </header>
    <GcImageComparison v-if="(file.binary || isPreviewableImageDiff(file)) && unsupportedImageFile !== file"
      :file="file" :repo-path="repoPath ?? null" @unsupported="unsupportedImageFile = file" />
    <GcEmptyState
      v-else-if="file.hunks.length === 0"
      icon="fileDiff"
      :line="DIFF_COPY.noHunks"
    />
    <GcDependencyDiffInsights
      v-else-if="repoPath"
      :context="dependencyContext"
    >
      <template #default="{ decorations, interact }">
        <GcVirtualDiff
          :key="path"
          :file-path="path"
          :hunks="file.hunks"
          :context-key="path"
          :decorations="decorations"
          :bounded="scrollContainer == null"
          :scroll-container="scrollContainer"
          @dependency-interaction="interact"
        />
      </template>
    </GcDependencyDiffInsights>
    <GcVirtualDiff
      v-else
      :key="path"
      :file-path="path"
      :hunks="file.hunks"
      :context-key="path"
      :bounded="scrollContainer == null"
      :scroll-container="scrollContainer"
    />
  </section>
</template>
