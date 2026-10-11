<script setup lang="ts">
import GcDependencySegments from '@/components/atoms/GcDependencySegments.vue'
import type { DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import type { DiffLine } from '@/types/generated/bindings'
import type { DiffTextRange } from '@/composables/diffPresentation'
import type { DiffSyntaxLanguage } from '@/constants/diffPresentation'

defineProps<{ line: DiffLine; decorations?: DependencyDecorations; language?: DiffSyntaxLanguage | null; changed?: DiffTextRange | null; preview?: boolean }>()
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction] }>()

defineSlots<{ gutter?(): unknown }>()
</script>

<template>
  <div :data-origin="line.origin" :class="[DIFF_ORIGINS[line.origin].classes, { 'diff-line-body--preview': preview }]" class="diff-line-body flex min-w-0 font-mono text-gc-12 leading-gc-body">
    <span :aria-label="DIFF_COPY.oldLine" data-old-line class="diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.oldLineno }}</span>
    <span :aria-label="DIFF_COPY.newLine" data-new-line class="diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.newLineno }}</span>
    <span :aria-label="DIFF_COPY.origins[line.origin]" data-origin-marker class="w-gc-20 shrink-0 select-none whitespace-pre text-center">{{ DIFF_ORIGINS[line.origin].marker }}</span>
    <slot name="gutter" />
    <GcDependencySegments :preview="preview" :line="line" :decorations="decorations" :language="language" :changed="changed" @dependency-interaction="emit('dependencyInteraction', $event)" />
  </div>
</template>

<style scoped>
.diff-gutter { width: var(--gc-review-gutter-width, var(--gc-size-56)); font-variant-numeric: tabular-nums; }
.diff-line-body[data-origin='addition'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-addition); }
.diff-line-body[data-origin='deletion'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-deletion); }
.diff-line-body[data-origin='addition'] { background: var(--gc-review-addition-background); }
.diff-line-body[data-review-new-line='true'] { background: var(--gc-review-new-line-background); }
.diff-line-body--preview { height: var(--gc-size-24); line-height: var(--gc-size-24); }
</style>
