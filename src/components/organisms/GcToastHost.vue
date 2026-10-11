<script setup lang="ts">
import GcToast from '@/components/molecules/GcToast.vue'
import { useToastStore } from '@/stores/toasts'
const store = useToastStore()
</script>
<template>
  <div class="pointer-events-none fixed bottom-10 right-4 z-[1000] flex max-h-[70vh] w-96 max-w-[calc(100vw-2rem)] flex-col gap-gc-8 overflow-y-auto" data-ui="toast-host" aria-live="assertive" aria-relevant="additions text">
    <GcToast v-for="toast in store.items" :key="toast.id" :toast="toast" />
  </div>
</template>
