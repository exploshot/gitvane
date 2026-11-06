<script setup lang="ts">
import { ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { PROGRAMME_COPY as copy, PROGRAMME_WINDOW_DEFAULT_DAYS, PROGRAMME_WINDOW_DEFAULT_START } from '@/constants/programme'
import type { ProgrammeBuildWindow } from '@/types/generated/bindings'

const props = defineProps<{ programmeId: string; window: ProgrammeBuildWindow | null; pending: boolean }>()
const emit = defineEmits<{ save: [window: ProgrammeBuildWindow] }>()
const zone = ref('')
const start = ref(PROGRAMME_WINDOW_DEFAULT_START)
const end = ref('')
const enabled = ref(false)
const days = ref<number[]>([])
watch([() => props.programmeId, () => props.window?.zone, () => props.window?.localStart,
  () => props.window?.localEnd, () => props.window?.enabled, () => props.window?.days.join(',')], () => {
  zone.value = props.window?.zone ?? Intl.DateTimeFormat().resolvedOptions().timeZone
  start.value = props.window?.localStart ?? PROGRAMME_WINDOW_DEFAULT_START
  end.value = props.window?.localEnd ?? ''
  enabled.value = props.window?.enabled ?? false
  days.value = [...(props.window?.days ?? PROGRAMME_WINDOW_DEFAULT_DAYS)]
}, { immediate: true })

function toggleDay(day: number, checked: boolean): void {
  days.value = checked ? [...days.value, day].sort((left, right) => left - right) : days.value.filter(item => item !== day)
}
function save(): void {
  emit('save', { programmeId: props.programmeId, zone: zone.value.trim(), localStart: start.value,
    localEnd: end.value.length === 0 ? null : end.value, days: days.value, enabled: enabled.value })
}
</script>

<template>
  <details class="programme-window" data-ui="programme.window">
    <summary>{{ copy.window }} · {{ window === null ? copy.noWindow : `${window.localStart} ${window.zone}` }}</summary>
    <form @submit.prevent="save">
      <GcFormField :label="copy.zone"><GcTextInput v-model="zone" required :disabled="pending" /></GcFormField>
      <GcFormField :label="copy.start"><GcTextInput v-model="start" type="time" required :disabled="pending" /></GcFormField>
      <GcFormField :label="copy.end"><GcTextInput v-model="end" type="time" :disabled="pending" /></GcFormField>
      <fieldset><legend>{{ copy.days }}</legend>
        <GcFormField v-for="(label, day) in copy.weekdays" :key="day" :label="label" inline>
          <GcTextInput type="checkbox" :checked="days.includes(day)" :disabled="pending" @update:checked="toggleDay(day, $event)" />
        </GcFormField>
      </fieldset>
      <GcFormField :label="copy.enabled" inline><GcTextInput v-model:checked="enabled" type="checkbox" :disabled="pending" /></GcFormField>
      <GcButton type="submit" :disabled="pending || zone.trim().length === 0 || start.length === 0 || (enabled && days.length === 0)">{{ copy.save }}</GcButton>
    </form>
  </details>
</template>

<style scoped>
.programme-window { min-width: 0; color: var(--gc-tx2); font-size: var(--gc-size-12); }
summary { cursor: pointer; overflow-wrap: anywhere; }
form { display: flex; flex-wrap: wrap; gap: var(--gc-size-12); padding: var(--gc-size-12) 0; align-items: end; }
fieldset { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); }
</style>
