<script setup lang="ts">
import { computed } from 'vue'
import { ISSUE_ASSETS } from '@/constants/issueAssets'
const props = defineProps<{ label: string; url?: string | null }>()
const emit = defineEmits<{ imageError: []; imageLoad: [] }>()
const initials = computed(() => Array.from(props.label.trim()).slice(0, ISSUE_ASSETS.initials).join('').toLocaleUpperCase())
</script>
<template>
  <span class="issue-avatar"><img v-if="url" :src="url" alt="" @load="emit('imageLoad')" @error="emit('imageError')" /><span v-else aria-hidden="true">{{ initials }}</span></span>
</template>
<style scoped>
.issue-avatar { display: inline-flex; align-items: center; justify-content: center; flex: none; width: 100%; height: 100%; overflow: hidden; border-radius: inherit; }
img { width: 100%; height: 100%; object-fit: cover; }
</style>
