<script setup lang="ts">
import { computed } from 'vue'
import { dependencySegments, dependencyDecorationState, dependencyTokenInteraction, DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import type { DecorationSpan, DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import type { DiffLine } from '@/types/generated/bindings'

const props = defineProps<{ line: DiffLine; decorations?: DependencyDecorations }>()
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction] }>()
const segments = computed(() => dependencySegments(props.line, props.decorations))
function interact(decoration: DecorationSpan, event: Event): void {
  const interaction = dependencyTokenInteraction(decoration, event)
  if (interaction !== null) emit('dependencyInteraction', interaction)
}

defineSlots<{ gutter?(): unknown }>()
</script>

<template>
  <div :data-origin="line.origin" :class="DIFF_ORIGINS[line.origin].classes" class="diff-line-body flex min-w-0 font-mono text-gc-12 leading-gc-body">
    <span :aria-label="DIFF_COPY.oldLine" data-old-line class="diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.oldLineno }}</span>
    <span :aria-label="DIFF_COPY.newLine" data-new-line class="diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.newLineno }}</span>
    <span :aria-label="DIFF_COPY.origins[line.origin]" data-origin-marker class="w-gc-20 shrink-0 select-none whitespace-pre text-center">{{ DIFF_ORIGINS[line.origin].marker }}</span>
    <slot name="gutter" />
    <code v-if="segments === null" data-content class="min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" style="overflow-wrap: anywhere">{{ line.content }}</code>
    <code v-else data-content class="min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" style="overflow-wrap: anywhere"><template v-for="(segment, index) in segments" :key="index"><button v-if="segment.decoration" type="button" data-dependency-token :data-dependency-name="segment.decoration.identity.name" :data-dependency-state="dependencyDecorationState(segment.decoration)" :class="[DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES[dependencyDecorationState(segment.decoration)]]" :aria-label="`${segment.decoration.identity.name}: ${DEPENDENCY_STATUS_COPY[dependencyDecorationState(segment.decoration)]}`" @mouseenter="interact(segment.decoration, $event)" @mouseleave="interact(segment.decoration, $event)" @focus="interact(segment.decoration, $event)" @blur="interact(segment.decoration, $event)" @click.stop="interact(segment.decoration, $event)" @keydown="interact(segment.decoration, $event)">{{ segment.text }}</button><template v-else>{{ segment.text }}</template></template></code>
  </div>
</template>

<style scoped>
.diff-gutter { width: var(--gc-review-gutter-width, var(--gc-size-56)); font-variant-numeric: tabular-nums; }
.diff-line-body[data-origin='addition'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-addition); }
.diff-line-body[data-origin='deletion'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-deletion); }
</style>
