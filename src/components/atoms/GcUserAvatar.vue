<script setup lang="ts">
defineProps<{ initials: string; label: string }>()
</script>

<template>
  <span :aria-label="label" :title="label" role="img" class="flex h-gc-30 w-gc-30 shrink-0 items-center justify-center rounded-[var(--gc-round)] bg-[image:var(--gc-avatar-gradient)] text-gc-11 font-semibold text-on-accent">
    {{ initials }}
  </span>
</template>
