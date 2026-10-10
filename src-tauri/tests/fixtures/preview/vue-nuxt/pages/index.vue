<script setup lang="ts">
import { ref } from 'vue'

const count = ref(0)
</script>

<template>
  <main>
    <button @click="count++">Nuxt count {{ count }}</button>
    <NuxtLink to="/detail">Detail</NuxtLink>
  </main>
</template>
