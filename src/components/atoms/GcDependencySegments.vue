<script setup lang="ts">
import { computed } from 'vue'
import GcDiffTextSegments from '@/components/atoms/GcDiffTextSegments.vue'
import { diffSyntaxRanges, diffTextSegments } from '@/composables/diffPresentation'
import type { DiffTextRange } from '@/composables/diffPresentation'
import type { DiffSyntaxLanguage } from '@/constants/diffPresentation'

import { dependencySegments, dependencyDecorationState, dependencyTokenInteraction, DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import { DIFF_WRAP_INDENT_MAX_CHARS } from '@/constants/diffPresentation'
import type { DecorationSpan, DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'
import type { DiffLine } from '@/types/generated/bindings'

const props = defineProps<{ line: DiffLine | null; decorations?: DependencyDecorations; language?: DiffSyntaxLanguage | null; changed?: DiffTextRange | null; preview?: boolean }>()
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction] }>()
const indentStyle = computed(() => ({ '--gc-diff-wrap-indent': `${Math.min(props.line?.content.match(/^ */)?.[0].length ?? 0, DIFF_WRAP_INDENT_MAX_CHARS)}ch` }))
const segments = computed(() => {
  const annotated = dependencySegments(props.line, props.decorations)
  const syntax = diffSyntaxRanges(props.line?.content ?? '', props.language ?? null)
  const changed = props.changed ?? null
  if (annotated === null && syntax.length === 0 && changed === null) return null
  let offset = 0
  return (annotated ?? [{ text: props.line?.content ?? '', decoration: null }]).map(segment => {
    const end = offset + segment.text.length
    const parts = segment.decoration === null
      ? diffTextSegments(segment.text, offset, syntax, changed)
      : [{ text: segment.text, syntax: null, changed: changed !== null && changed.start < end && changed.end > offset }]
    offset = end
    return { ...segment, parts }
  })
})

function interact(decoration: DecorationSpan, event: Event): void {
  const interaction = dependencyTokenInteraction(decoration, event)
  if (interaction !== null) emit('dependencyInteraction', interaction)
}
</script>

<template>
  <code v-if="segments === null" data-content :class="{ 'dependency-segments--preview': preview }" class="diff-code min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" :style="indentStyle">{{ line?.content }}</code>
  <code v-else data-content :class="{ 'dependency-segments--preview': preview }" class="diff-code min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" :style="indentStyle"><template v-for="(segment, index) in segments" :key="index"><button v-if="segment.decoration" type="button" data-dependency-token :data-dependency-name="segment.decoration.identity.name" :data-dependency-state="dependencyDecorationState(segment.decoration)" :class="[DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES[dependencyDecorationState(segment.decoration)]]" :aria-label="`${segment.decoration.identity.name}: ${DEPENDENCY_STATUS_COPY[dependencyDecorationState(segment.decoration)]}`" @mouseenter="interact(segment.decoration, $event)" @mouseleave="interact(segment.decoration, $event)" @focus="interact(segment.decoration, $event)" @blur="interact(segment.decoration, $event)" @click.stop="interact(segment.decoration, $event)" @keydown="interact(segment.decoration, $event)"><GcDiffTextSegments :segments="segment.parts" :origin="line?.origin" /></button><GcDiffTextSegments v-else :segments="segment.parts" :origin="line?.origin" /></template></code>
</template>

<style scoped>
.diff-code { overflow-wrap: anywhere; padding-inline-start: var(--gc-diff-wrap-indent); text-indent: calc(var(--gc-diff-wrap-indent) * -1); }
.dependency-segments--preview { overflow: hidden; text-overflow: ellipsis; white-space: pre; }
</style>
