<script setup lang="ts">
import { ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { SECTION_LABEL_CLASSES } from '@/constants/shell'

withDefaults(defineProps<{ label: string; meta?: string; emphasis?: boolean }>(), { meta: undefined, emphasis: false })

const open = ref(true)

function toggle(): void {
  open.value = !open.value
}
</script>

<template>
  <section class="mt-gc-10">
    <h2 class="px-gc-12 pb-gc-4 pt-gc-6">
      <button
        type="button"
        :aria-expanded="open"
        :class="SECTION_LABEL_CLASSES"
        class="flex w-full items-center gap-gc-6 text-left"
        @click="toggle"
      >
        <span>{{ label }}</span>
        <span v-if="meta !== undefined" :class="emphasis ? 'font-bold text-ac2' : 'text-tx3'">{{ meta }}</span>
        <GcIcon name="chevron" size="branch" :class="open ? '' : '-rotate-90'" class="ml-auto" />
      </button>
    </h2>
    <div v-if="open"><slot /></div>
  </section>
</template>
