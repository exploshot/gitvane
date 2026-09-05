<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { REF_ICONS, REF_TONES } from '@/constants/repositoryView'
import type { RefTone } from '@/constants/repositoryView'

defineProps<{ label: string; tone: RefTone }>()
</script>

<template>
  <span
    :data-ref-tone="tone"
    :class="REF_TONES[tone]"
    class="inline-flex h-gc-19 shrink-0 items-center gap-gc-5 rounded-gc-5 border px-gc-7 text-gc-11 font-semibold leading-none"
  >
    <GcIcon :name="REF_ICONS[tone]" size="chip" />
    {{ label }}
  </span>
</template>
