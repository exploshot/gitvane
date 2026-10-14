<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import type { IconName } from '@/constants/shell'
import { SECTION_LABEL_CLASSES, SECTION_PANEL_CLASSES } from '@/constants/shell'

withDefaults(defineProps<{
  title: string | null
  variant: 'panel' | 'eyebrow'
  count?: number | string | null
  icon?: IconName
  tooltip?: string
  as?: string
  collapsible?: boolean
  expanded?: boolean
  toggleUi?: string
  toggleClass?: string
  countUi?: string
  treeFocus?: boolean
  wrapTitle?: boolean
  toggleAttrs?: Readonly<Record<string, string | number | boolean>> | null
}>(), { as: 'h2', count: null, toggleAttrs: null })
defineEmits<{ toggle: [] }>()
</script>

<template>
  <div class="flex min-h-gc-20 min-w-0 items-center gap-gc-8" :title="tooltip">
    <component :is="as" v-if="!collapsible" class="flex min-w-0 items-center gap-gc-8" :class="variant === 'panel' ? SECTION_PANEL_CLASSES : SECTION_LABEL_CLASSES">
      <GcIcon v-if="icon" :name="icon" size="branch" class="shrink-0 text-tx2" />
      <slot v-else name="leading" />
      <span class="min-w-0" :class="wrapTitle ? 'whitespace-normal break-words' : 'truncate'">{{ title }}</span>
    </component>
    <GcButton v-else unstyled type="button" v-bind="toggleAttrs ?? {}" :aria-expanded="expanded" :data-ui="toggleUi" :data-tree-focus="treeFocus ? '' : undefined"
      class="flex h-full min-w-0 flex-1 items-center gap-gc-6 rounded-gc-4 text-left focus-visible:outline focus-visible:outline-ac"
      :class="[toggleClass, variant === 'panel' ? SECTION_PANEL_CLASSES : SECTION_LABEL_CLASSES]" @click="$emit('toggle')">
      <GcIcon name="chevron" size="branch" :class="expanded ? '' : '-rotate-90'" class="shrink-0" />
      <GcIcon v-if="icon" :name="icon" size="branch" class="shrink-0 text-tx2" />
      <slot v-else name="leading" />
      <span class="min-w-0" :class="wrapTitle ? 'whitespace-normal break-words' : 'truncate'">{{ title }}</span>
      <GcCountBadge v-if="count !== null && count !== undefined" data-section-count :data-ui="countUi" class="ml-auto" :count="count" />
    </GcButton>
    <GcCountBadge v-if="!collapsible && count !== null && count !== undefined" data-section-count :data-ui="countUi" class="ml-auto" :count="count" />
    <span v-if="$slots.actions" class="ml-auto inline-flex shrink-0 items-center gap-gc-2"><slot name="actions" /></span>
  </div>
</template>
