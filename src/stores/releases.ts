import { defineStore } from 'pinia'

import { RELEASE_COPY, RELEASE_MESSAGE_IDENTITY } from '@/constants/releases'
import { commands } from '@/api/ipcCommands'
import { useMessagesStore } from '@/stores/messages'
import type { ChangelogReport } from '@/types/generated/bindings'

interface ReleaseLoad {
  report: ChangelogReport | null
  error: string | null
}

export const useReleasesStore = defineStore('releases', {
  actions: {
    async loadChangelog(path: string | null, tags: string[], from: string, to: string, current: () => boolean): Promise<ReleaseLoad> {
      const fail = (message: string): ReleaseLoad => {
        if (current()) useMessagesStore().add({ key: JSON.stringify([RELEASE_MESSAGE_IDENTITY, path, from, to, message]),
          severity: 'error', source: RELEASE_COPY.progress, text: message })
        return { report: null, error: message }
      }
      if (path === null) return fail(RELEASE_COPY.unavailable)
      if (tags.length < 2) return fail(RELEASE_COPY.noTags)
      if (from === to || !tags.includes(from) || !tags.includes(to)) return fail(RELEASE_COPY.selectDifferent)
      try {
        const result = await commands.getChangelog(path, from, to)
        if (!current()) return { report: null, error: null }
        if (result.status === 'error' || result.data.fromRef !== from || result.data.toRef !== to) return fail(RELEASE_COPY.unavailable)
        return { report: result.data, error: null }
      } catch {
        return fail(RELEASE_COPY.unavailable)
      }
    },
  },
})
