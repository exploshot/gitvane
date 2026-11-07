<script setup lang="ts" generic="T extends string | number">
import { computed, inject, nextTick, onBeforeUpdate, ref, useAttrs, useId, useSlots } from 'vue'
import type { Ref } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcListbox from '@/components/atoms/GcListbox.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import {
  advanceTypeahead, collectSlotChoices, firstEnabledIndex, lastEnabledIndex, listboxOptionId, stepEnabledIndex, typeaheadIndex,
} from '@/composables/listboxNavigation'
import type { ListboxChoice, TypeaheadState } from '@/composables/listboxNavigation'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
import {
  SELECT_FRAME_ATTRS, SELECT_GEOMETRY, SELECT_KEYS, SELECT_LISTENER_ATTR, SELECT_NO_INDEX, SELECT_SHARED_NAME_ATTRS, SELECT_TIMING, SELECT_UI_SUFFIX,
} from '@/constants/select'

defineOptions({ inheritAttrs: false })
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
const props = withDefaults(defineProps<{ modelValue?: T | number | null; value?: T | number | null; size?: 'default' | 'compact'; variant?: 'default' | 'settings'; surface?: 'raised' | 'sunken'; label?: string; disabled?: boolean; options?: readonly { value: T; label: string; disabled?: boolean }[] }>(), { size: 'default', variant: 'default' })
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
const attrs = useAttrs()
const slots = useSlots()
const listboxId = `gc-select-listbox-${useId()}`
const triggerElement = ref<HTMLElement | null>(null)
const nativeSelect = ref<HTMLSelectElement | null>(null)
const isOpen = ref(false)
const activeIndex = ref(SELECT_NO_INDEX)
const popupMinWidth = ref(0)
let typed: TypeaheadState = { query: '', at: 0 }

const optionChoices = computed<ListboxChoice[]>(() => (props.options ?? []).map(option => ({ value: String(option.value), label: option.label, disabled: option.disabled === true })))
const currentValue = computed(() => {
  const value = props.modelValue ?? props.value
  return value === undefined || value === null ? '' : String(value)
})
const required = computed(() => attrs.required !== undefined && attrs.required !== false)
const activeOptionId = computed(() => isOpen.value && activeIndex.value !== SELECT_NO_INDEX ? listboxOptionId(listboxId, activeIndex.value) : undefined)
const listboxLabel = computed(() => typeof attrs['aria-label'] === 'string' ? attrs['aria-label'] : props.label)

const dataUi = computed(() => typeof attrs['data-ui'] === 'string' ? attrs['data-ui'] : undefined)
const triggerUi = computed(() => dataUi.value === undefined ? undefined : `${dataUi.value}${SELECT_UI_SUFFIX.trigger}`)
const popupUi = computed(() => dataUi.value === undefined ? undefined : `${dataUi.value}${SELECT_UI_SUFFIX.popup}`)

let renderedChoices: ListboxChoice[] | null = null
onBeforeUpdate(() => { renderedChoices = null })

function choices(): ListboxChoice[] {
  renderedChoices ??= [...optionChoices.value, ...collectSlotChoices(slots.default?.() ?? [])]
  return renderedChoices
}

function selectedIndex(): number {
  return props.modelValue === undefined && props.value === undefined ? SELECT_NO_INDEX : choices().findIndex(choice => choice.value === currentValue.value)
}

function selectedLabel(): string {
  return choices()[selectedIndex()]?.label ?? ''
}

function attrsWhere(keep: (name: string) => boolean): Record<string, unknown> {
  return Object.fromEntries(Object.entries(attrs).filter(([name]) => keep(name)))
}
function triggerAttrs(): Record<string, unknown> {
  return attrsWhere(name => SELECT_FRAME_ATTRS.includes(name) || SELECT_SHARED_NAME_ATTRS.includes(name) || SELECT_LISTENER_ATTR.test(name))
}
function nativeAttrs(): Record<string, unknown> {
  return attrsWhere(name => !SELECT_FRAME_ATTRS.includes(name) && !SELECT_LISTENER_ATTR.test(name))
}

function open(): void {
  if (props.disabled || isOpen.value) return
  popupMinWidth.value = triggerElement.value?.offsetWidth ?? 0
  const available = choices()
  const selected = available[selectedIndex()]
  activeIndex.value = selected !== undefined && !selected.disabled ? selectedIndex() : firstEnabledIndex(available)
  isOpen.value = true
}

function close(): void {
  isOpen.value = false
  activeIndex.value = SELECT_NO_INDEX
}

function choose(index: number): void {
  const choice = choices()[index]
  const native = nativeSelect.value
  close()
  if (choice === undefined || choice.disabled || native === null || choice.value === currentValue.value) return
  native.value = choice.value
  native.dispatchEvent(new Event('change', { bubbles: true }))
}

function onNativeChange(event: Event): void {
  if (event.target instanceof HTMLSelectElement) emit('update:modelValue', event.target.value as T)
}

function onTriggerClick(event: MouseEvent): void {
  if (event.target === nativeSelect.value || props.disabled) return
  if (isOpen.value) close()
  else open()
}

function isTypeahead(event: KeyboardEvent): boolean {
  if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) return false
  return event.key !== SELECT_KEYS.space || typed.query !== '' && Date.now() - typed.at <= SELECT_TIMING.typeaheadResetMs
}

function typeahead(key: string): void {
  typed = advanceTypeahead(typed, key, Date.now(), SELECT_TIMING.typeaheadResetMs)
  const index = typeaheadIndex(choices(), activeIndex.value, typed.query)
  if (index !== SELECT_NO_INDEX) activeIndex.value = index
}

function onKeydown(event: KeyboardEvent): void {
  if (props.disabled) return
  const wasOpen = isOpen.value
  if (event.key === SELECT_KEYS.leave) {
    close()
    return
  }
  if (event.key === SELECT_KEYS.dismiss) {
    if (!wasOpen) return
    event.preventDefault()
    event.stopPropagation()
    close()
    return
  }
  if (isTypeahead(event)) {
    event.preventDefault()
    open()
    typeahead(event.key)
    return
  }
  if (event.key === SELECT_KEYS.confirm || event.key === SELECT_KEYS.space) {
    event.preventDefault()
    if (wasOpen) choose(activeIndex.value)
    else open()
    return
  }
  if (event.key === SELECT_KEYS.next || event.key === SELECT_KEYS.previous) {
    event.preventDefault()
    open()
    if (wasOpen) activeIndex.value = stepEnabledIndex(choices(), activeIndex.value, event.key === SELECT_KEYS.next ? 1 : -1)
    return
  }
  if (event.key === SELECT_KEYS.first || event.key === SELECT_KEYS.last) {
    event.preventDefault()
    open()
    activeIndex.value = event.key === SELECT_KEYS.first ? firstEnabledIndex(choices()) : lastEnabledIndex(choices())
  }
}

function onTriggerBlur(event: FocusEvent): void {
  if (event.relatedTarget instanceof Node && triggerElement.value?.contains(event.relatedTarget)) return
  close()
}

function onPopoverClose(): void {
  close()
}

function focusTrigger(): void {
  void nextTick(() => triggerElement.value?.focus())
}
</script>

<template>
  <div
    ref="triggerElement" role="combobox" class="gc-select" :data-ui="triggerUi" :tabindex="disabled ? -1 : 0" aria-haspopup="listbox" :aria-expanded="isOpen"
    :aria-controls="isOpen ? listboxId : undefined" :aria-activedescendant="activeOptionId" :aria-label="label" :aria-describedby="hintId"
    :aria-disabled="disabled ? 'true' : undefined" :aria-required="required ? 'true' : undefined"
    :class="{ 'gc-select-compact': size === 'compact', 'gc-select-settings': variant === 'settings', 'gc-select-surface': surface, 'gc-select-sunken': surface === 'sunken', 'gc-select-disabled': disabled }"
    v-bind="triggerAttrs()" @click="onTriggerClick" @keydown="onKeydown" @blur="onTriggerBlur"
  >
    <span class="gc-select-value">{{ selectedLabel() }}</span>
    <GcIcon name="chevronDown" size="tiny" class="gc-select-chevron" />
    <select ref="nativeSelect" class="gc-select-native" aria-hidden="true" tabindex="-1" :value="currentValue" :aria-label="label" :aria-describedby="hintId" :disabled="disabled" v-bind="nativeAttrs()" @change="onNativeChange" @focus="focusTrigger">
      <option v-for="(choice, index) in choices()" :key="index" :value="choice.value" :disabled="choice.disabled">{{ choice.label }}</option>
    </select>
    <GcPopover
      :open="isOpen" :anchor="triggerElement" :label="listboxLabel" placement="belowStart" surface-variant="menu" role="group"
      class="gc-select-popup" :data-ui="popupUi" :layer="SELECT_GEOMETRY.layer" :style="{ minWidth: `${popupMinWidth}px` }" @close="onPopoverClose" @mousedown.prevent
    >
      <GcListbox :id="listboxId" :label="listboxLabel" :options="choices()" :selected-index="selectedIndex()" :active-index="activeIndex" @choose="choose" @hover="activeIndex = $event" />
    </GcPopover>
  </div>
</template>

<style scoped>
.gc-select { position: relative; display: inline-flex; min-width: 0; align-items: center; justify-content: space-between; gap: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); cursor: pointer; }
.gc-select:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.gc-select-value { min-width: 0; flex: 1; overflow: hidden; padding: var(--gc-size-4) var(--gc-size-8); text-overflow: ellipsis; white-space: nowrap; text-align: left; }
.gc-select-chevron { flex: none; margin-right: var(--gc-size-8); color: var(--gc-tx2); }
.gc-select-native { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; pointer-events: none; }
.gc-select-compact { min-height: var(--gc-size-28); font-size: var(--gc-size-12); }
.gc-select-settings { height: var(--gc-size-30); border-radius: var(--gc-size-8); font-size: var(--gc-size-12_5); }
.gc-select-compact .gc-select-value, .gc-select-settings .gc-select-value { padding-block: 0; }
.gc-select-settings .gc-select-value { padding-inline: var(--gc-size-11); }
.gc-select-sunken { background: var(--gc-bg); }
.gc-select-disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
:global(.gc-select-popup) { max-height: 40vh; overflow-y: auto; }
</style>
