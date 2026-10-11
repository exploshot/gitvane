<script setup lang="ts">
import { computed, ref } from 'vue'
import { diffSyntaxRanges, diffTextSegments } from '@/composables/diffPresentation'
import { FLOW_COPY } from '@/constants/flows'
import GcTextarea from '@/components/atoms/GcTextarea.vue'

const props = defineProps<{ modelValue: string; errorLine?: number | null }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const gutter = ref<HTMLElement | null>(null)
const highlight = ref<HTMLElement | null>(null)
const lines = computed(() => props.modelValue.split('\n').map((line, index) => {
  const syntax = diffSyntaxRanges(line, 'config')
  const key = /^(?:\s*-\s*)?\s*([\w-]+):/.exec(line)
  if (key?.[1]) {
    const start = line.indexOf(key[1])
    syntax.push({ start, end: start + key[1].length, kind: 'keyword' })
    syntax.sort((left, right) => left.start - right.start)
  }
  return { number: index + 1, segments: diffTextSegments(line, 0, syntax, null) }
}))
function scroll(event: Event): void {
  const source = event.target as HTMLTextAreaElement
  if (gutter.value) gutter.value.scrollTop = source.scrollTop
  if (highlight.value) {
    highlight.value.scrollTop = source.scrollTop
    highlight.value.scrollLeft = source.scrollLeft
  }
}
</script>

<template>
  <div class="yaml-editor">
    <div ref="gutter" class="yaml-gutter" aria-hidden="true">
      <div v-for="line in lines" :key="line.number" :class="{ invalid: errorLine === line.number }">{{ line.number }}</div>
    </div>
    <div class="yaml-code">
      <pre ref="highlight" aria-hidden="true"><span v-for="line in lines" :key="line.number" class="yaml-line" :class="{ invalid: errorLine === line.number }"><template v-for="(segment, index) in line.segments" :key="index"><span :data-syntax="segment.syntax ?? undefined">{{ segment.text }}</span></template>{{ '\n' }}</span></pre>
      <GcTextarea :model-value="modelValue" :aria-label="FLOW_COPY.yaml" data-ui="flow.yaml-editor" spellcheck="false"
        @update:model-value="emit('update:modelValue', $event)" @scroll="scroll" />
    </div>
  </div>
</template>

<style scoped>
.yaml-editor { display: flex; flex: 1; min-height: 0; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); }
.yaml-gutter { flex: none; overflow: hidden; padding: var(--gc-size-8); color: var(--gc-tx3); text-align: right; border-right: var(--gc-size-1) solid var(--gc-bd); font: var(--gc-size-12)/1.6 monospace; }
.yaml-gutter .invalid { color: var(--gc-red); font-weight: bold; }
.yaml-code { position: relative; flex: 1; min-width: 0; }
.yaml-code pre, .yaml-code textarea { position: absolute; inset: 0; width: 100%; height: 100%; margin: 0; padding: var(--gc-size-8); border: 0; overflow: auto; white-space: pre; tab-size: 2; font: var(--gc-size-12)/1.6 monospace; }
.yaml-code pre { pointer-events: none; color: var(--gc-tx); }
.yaml-code textarea { resize: none; background: transparent; color: transparent; caret-color: var(--gc-tx); -webkit-text-fill-color: transparent; }
.yaml-code textarea::selection { background: var(--gc-acbg); }
.yaml-line.invalid { background: color-mix(in srgb, var(--gc-red) 15%, transparent); }
[data-syntax='keyword'] { color: var(--gc-ac2); }
[data-syntax='string'] { color: var(--gc-teal); }
[data-syntax='number'] { color: var(--gc-amber); }
[data-syntax='comment'] { color: var(--gc-tx3); }
</style>
