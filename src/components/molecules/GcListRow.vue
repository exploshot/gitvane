<script setup lang="ts">
import { ref, useAttrs } from 'vue'
import { LIST_ROW_BASE_CLASSES, LIST_ROW_DENSITIES, LIST_ROW_LAYOUTS, LIST_ROW_SELECTED_CLASSES } from '@/constants/shell'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  fullTitle: string
  selected?: boolean
  density?: keyof typeof LIST_ROW_DENSITIES
  layout?: keyof typeof LIST_ROW_LAYOUTS
  textWrap?: 'truncate' | 'wrap'
  disabled?: boolean
  as?: 'button' | 'a' | 'div'
  nativeTitle?: boolean
  metaShrink?: boolean
}>(), { selected: false, density: 'comfortable', layout: 'inline', textWrap: 'truncate', disabled: false, as: 'button', nativeTitle: true, metaShrink: false })

const emit = defineEmits<{ click: [event: MouseEvent] }>()
const attrs = useAttrs()
const element = ref<HTMLElement | null>(null)

function rowRole(): string | undefined {
  return typeof attrs.role === 'string' ? attrs.role : undefined
}

function rowTabindex(): string | number | undefined {
  if (props.disabled) return -1
  const value = attrs.tabindex
  if (typeof value === 'string' || typeof value === 'number') return value
  return props.as === 'div' ? 0 : undefined
}

function rowSelected(): boolean | string | undefined {
  const value = attrs['aria-selected']
  if (typeof value === 'boolean' || typeof value === 'string') return value
  return rowRole() === 'option' || rowRole() === 'treeitem' ? props.selected : undefined
}

function rowCurrent(): string | undefined {
  const value = attrs['aria-current']
  if (typeof value === 'string') return value
  return props.selected && rowRole() !== 'option' && rowRole() !== 'treeitem' ? 'true' : undefined
}

function activate(event: MouseEvent): void {
  if (props.disabled) {
    event.preventDefault()
    event.stopPropagation()
    return
  }
  emit('click', event)
}

function onKeydown(event: KeyboardEvent): void {
  if (props.as !== 'div' || props.disabled || event.target !== event.currentTarget) return
  if (event.key !== 'Enter' && event.key !== ' ') return
  event.preventDefault()
  element.value?.click()
}
</script>

<template>
  <component
    :is="as"
    ref="element"
    v-bind="attrs"
    :title="nativeTitle ? fullTitle : undefined"
    :type="as === 'button' ? 'button' : undefined"
    :disabled="as === 'button' ? disabled : undefined"
    :aria-disabled="disabled || undefined"
    :role="as === 'div' ? (rowRole() ?? 'button') : rowRole()"
    :tabindex="rowTabindex()"
    :aria-selected="rowSelected()"
    :aria-current="rowCurrent()"
    :class="['gc-list-row', LIST_ROW_BASE_CLASSES, LIST_ROW_DENSITIES[density], LIST_ROW_LAYOUTS[layout], selected && LIST_ROW_SELECTED_CLASSES]"
    @click="activate"
    @keydown="onKeydown"
  >
    <slot v-if="$slots.default" />
    <template v-else>
      <span v-if="$slots.leading" class="flex shrink-0 items-center gap-gc-4"><slot name="leading" /></span>
      <span class="flex min-w-0 flex-1 flex-col">
        <span class="min-w-0" :class="textWrap === 'wrap' ? 'whitespace-normal break-words' : 'truncate'"><slot name="title" /></span>
        <span v-if="$slots.subtitle" class="min-w-0 text-gc-11 text-tx3" :class="textWrap === 'wrap' ? 'whitespace-normal break-words' : 'truncate'"><slot name="subtitle" /></span>
      </span>
      <span v-if="$slots.meta" :class="metaShrink ? 'shrink' : 'shrink-0'" class="flex min-w-0 max-w-full items-center gap-gc-6 text-gc-11 text-tx3"><slot name="meta" /></span>
      <span v-if="$slots.actions" class="flex shrink-0 items-center gap-gc-6"><slot name="actions" /></span>
    </template>
  </component>
</template>

<style scoped>
.gc-list-row:focus-visible { outline: none; box-shadow: inset 0 0 0 var(--gc-size-2) var(--gc-ac); }
</style>
