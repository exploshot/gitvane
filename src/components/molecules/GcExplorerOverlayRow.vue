<script setup lang="ts">
withDefaults(defineProps<{ confirming?: boolean; selected?: boolean }>(), { confirming: false, selected: false })
</script>

<template>
  <div class="group relative flex h-full min-h-gc-28 min-w-0 items-center px-gc-4" :class="selected ? 'bg-acbg' : ''">
    <div v-if="confirming" class="flex h-full min-w-0 flex-1 items-center gap-gc-4 px-gc-8 text-gc-11">
      <slot name="confirm" />
    </div>
    <template v-else>
      <slot />
      <div
        data-explorer-overlay-actions
        class="pointer-events-none absolute inset-y-0 right-gc-4 flex items-center gap-gc-2 pl-gc-4 opacity-0 group-focus-within:pointer-events-auto group-focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100"
        :class="selected ? 'bg-acbg' : 'bg-panel group-focus-within:bg-elev group-hover:bg-elev'"
      >
        <slot name="actions" />
      </div>
    </template>
  </div>
</template>
