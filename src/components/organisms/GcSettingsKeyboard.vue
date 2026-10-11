<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcShortcutRecorder from '@/components/molecules/GcShortcutRecorder.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { KEYBOARD_BINDING_COPY, KEYBOARD_SHORTCUTS, keyboardShortcutChord, resolvedKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { SETTINGS_COPY, SETTINGS_DETAIL_COPY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
const isMac = reservesMacOsChromeInset()
const bindings = computed(() => settings.settings.keyboard.bindings)
</script>

<template>
  <GcSettingsGroup :title="SETTINGS_DETAIL_COPY.shortcutsGroup">
    <GcSettingsRow v-for="shortcut in KEYBOARD_SHORTCUTS" :key="shortcut.id" :label="shortcut.label">
      <GcShortcutRecorder :tokens="keyboardShortcutChord(resolvedKeyboardShortcut(shortcut, bindings), isMac)"
        :disabled="settings.busy || !settings.loaded" :changed="bindings[shortcut.id] !== undefined"
        @record="settings.setKeyboardBinding(shortcut.id, $event)" @reset="settings.resetKeyboardBinding(shortcut.id)" />
    </GcSettingsRow>
    <div class="gc-settings-row"><GcButton :disabled="settings.busy || !settings.loaded" @click="settings.resetKeyboardBindings()">{{ KEYBOARD_BINDING_COPY.resetAll }}</GcButton></div>
  </GcSettingsGroup>
  <p class="gc-settings-description">{{ SETTINGS_COPY.keyboardHint }}</p>
</template>
