<script setup lang="ts">
defineProps<{ ui: string }>()
</script>

<template>
  <li :data-ui="ui" class="flex min-w-0 items-center gap-gc-12 rounded-gc-8 border border-bd p-gc-10">
    <div class="min-w-0 flex-1"><slot /></div>
    <slot name="trailing" />
  </li>
</template>
