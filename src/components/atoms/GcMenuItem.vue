<script setup lang="ts">
withDefaults(defineProps<{ href?: string; disabled?: boolean; unavailable?: boolean }>(), { href: undefined, disabled: false, unavailable: false })
</script>

<template>
  <a v-if="href !== undefined" role="menuitem" class="gc-menu-item" :href="href" target="_blank" rel="noopener noreferrer"><slot /></a>
  <button v-else type="button" role="menuitem" class="gc-menu-item" :disabled="disabled" :aria-disabled="unavailable ? 'true' : undefined"><slot /></button>
</template>

<style scoped>
.gc-menu-item { display: block; width: 100%; padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); color: var(--gc-tx2); text-align: left; white-space: nowrap; }
.gc-menu-item:hover:not(:disabled), .gc-menu-item:focus-visible { background: var(--gc-elev); color: var(--gc-tx); }
.gc-menu-item:disabled { cursor: not-allowed; opacity: var(--gc-opacity-disabled); }
.gc-menu-item[aria-disabled="true"] { cursor: not-allowed; opacity: var(--gc-opacity-disabled); }
</style>
