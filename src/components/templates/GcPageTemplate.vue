<script setup lang="ts">
withDefaults(defineProps<{ rootTag?: 'div' | 'section' }>(), { rootTag: 'div' })
</script>

<template>
  <component :is="rootTag" class="gc-page-template">
    <slot name="header" />
    <div class="gc-page-template-body">
      <div class="gc-page-template-main"><slot /></div>
      <aside v-if="$slots.side" class="gc-page-template-side"><slot name="side" /></aside>
    </div>
  </component>
</template>

<style scoped>
.gc-page-template { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.gc-page-template-body { display: flex; flex: 1; min-height: 0; }
.gc-page-template-main { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; }
.gc-page-template-side { min-width: 0; }
</style>
