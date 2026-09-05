<script setup lang="ts">
import { AVATAR_SIZES } from '@/constants/repositoryView'

withDefaults(defineProps<{
  initials: string
  label: string
  size?: keyof typeof AVATAR_SIZES
}>(), { size: 'rail' })
</script>

<template>
  <span :aria-label="label" :title="label" role="img" :class="AVATAR_SIZES[size]" class="flex shrink-0 items-center justify-center rounded-[var(--gc-round)] bg-[image:var(--gc-avatar-gradient)] font-semibold text-on-accent">
    {{ initials }}
  </span>
</template>
