<script setup lang="ts">
import { computed } from 'vue'

import { dependencySegments, dependencyDecorationState, dependencyTokenInteraction, DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import type { DecorationSpan, DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'
import type { DiffLine } from '@/types/generated/bindings'

const props = defineProps<{ line: DiffLine | null; decorations?: DependencyDecorations }>()
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction] }>()
const segments = computed(() => dependencySegments(props.line, props.decorations))

function interact(decoration: DecorationSpan, event: Event): void {
  const interaction = dependencyTokenInteraction(decoration, event)
  if (interaction !== null) emit('dependencyInteraction', interaction)
}
</script>

<template>
  <code v-if="segments === null" data-content class="min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" style="overflow-wrap: anywhere">{{ line?.content }}</code>
  <code v-else data-content class="min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" style="overflow-wrap: anywhere"><template v-for="(segment, index) in segments" :key="index"><button v-if="segment.decoration" type="button" data-dependency-token :data-dependency-name="segment.decoration.identity.name" :data-dependency-state="dependencyDecorationState(segment.decoration)" :class="[DEPENDENCY_TOKEN_CLASSES, DEPENDENCY_STATUS_CLASSES[dependencyDecorationState(segment.decoration)]]" :aria-label="`${segment.decoration.identity.name}: ${DEPENDENCY_STATUS_COPY[dependencyDecorationState(segment.decoration)]}`" @mouseenter="interact(segment.decoration, $event)" @mouseleave="interact(segment.decoration, $event)" @focus="interact(segment.decoration, $event)" @blur="interact(segment.decoration, $event)" @click.stop="interact(segment.decoration, $event)" @keydown="interact(segment.decoration, $event)">{{ segment.text }}</button><template v-else>{{ segment.text }}</template></template></code>
</template>
