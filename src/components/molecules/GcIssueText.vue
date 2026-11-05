<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { computed, inject, nextTick, onScopeDispose, ref, watch } from 'vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { issueReferences } from '@/composables/issueReferences'
import type { IssueReference } from '@/composables/issueReferences'
import type { IssueHoverScope } from '@/composables/useIssueHovercard'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
const props = withDefaults(defineProps<{ text: string; reference?: IssueReference; pillTabindex?: number; scope?: IssueHoverScope | null }>(), { pillTabindex: 0 })
const root = ref<HTMLElement | null>(null)
const hover = inject(ISSUE_HOVER_CONTEXT, null)
const references = computed(() => {
  const scope = props.scope
  if (hover === null || scope === null) return []
  const parsed = props.reference === undefined
    ? issueReferences(props.text, scope?.bindings ?? hover.bindings.value, scope === undefined ? hover.provider.value : scope.provider)
    : [{ ...props.reference, start: 0, end: props.text.length }]
  return parsed.map(reference => ({ ...reference, scope }))
})
const owner = Symbol('issue-text')
watch([references, root], async ([value, element]) => {
  await nextTick()
  if (value !== references.value || element !== root.value || element === null) return
  hover?.register?.(owner, value, [...element.querySelectorAll<HTMLElement>('.issue-pill')])
}, { immediate: true, flush: 'post' })
onScopeDispose(() => hover?.register?.(owner, null))
const parts = computed(() => {
  const result: { text: string; reference?: IssueReference & { scope?: IssueHoverScope } }[] = []
  let offset = 0
  for (const reference of references.value) {
    result.push({ text: props.text.slice(offset, reference.start) }, { text: props.text.slice(reference.start, reference.end), reference })
    offset = reference.end
  }
  result.push({ text: props.text.slice(offset) })
  return result
})
function enter(reference: IssueReference | undefined, event: Event): void {
  if (!reference || !(event.currentTarget instanceof HTMLElement)) return
  hover?.enter(reference, event.currentTarget)
}
function keydown(event: KeyboardEvent, reference: IssueReference): void {
  if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); event.stopPropagation(); enter(reference, event) }
  hover?.focusCard(event)
}
defineExpose({ leave: (event: MouseEvent | FocusEvent) => hover?.leave(event), dismiss: () => hover?.dismiss(), firstPill: () => root.value?.querySelector<HTMLButtonElement>('.issue-pill') ?? null })
</script>
<template>
  <span ref="root" class="issue-text">
    <template v-for="(part, index) in parts" :key="index">
      <GcButton unstyled v-if="part.reference" class="issue-pill" type="button" :tabindex="pillTabindex" aria-haspopup="dialog" :aria-label="`${copy.open} ${part.text}`"
        :aria-expanded="hover?.active(part.reference)" :aria-controls="hover?.active(part.reference) ? hover.id : undefined"
        @mouseenter.stop="enter(part.reference, $event)" @mouseleave="hover?.leave($event)" @focus="enter(part.reference, $event)"
        @blur="hover?.leave($event)" @click.stop="enter(part.reference, $event)" @keydown="keydown($event, part.reference)"><GcStatusPill tone="accent" :label="part.text" /></GcButton>
      <template v-else>{{ part.text }}</template>
    </template>
  </span>
</template>
<style scoped>
.issue-pill { pointer-events: auto; display: inline; font: inherit; cursor: pointer; }
.issue-pill:hover, .issue-pill:focus-visible { outline: 1px solid var(--gc-ac); }
</style>
