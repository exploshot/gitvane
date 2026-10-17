import { defineStore } from 'pinia'

import { REVIEW_DETAIL_PANE_COPY, REVIEW_DETAIL_PANE_STORAGE_PREFIX } from '@/constants/reviewDetailPane'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { writeStoredJson } from '@/utils/storedJson'

interface StoredReviewPaneLayout {
  width: number
  collapsed: boolean
  maximized: boolean
}

export const useReviewPaneLayoutStore = defineStore('reviewPaneLayout', {
  actions: {
    persist(viewerKey: string, layout: StoredReviewPaneLayout): boolean {
      const saved = writeStoredJson(`${REVIEW_DETAIL_PANE_STORAGE_PREFIX}${viewerKey}`, layout)
      if (!saved) useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
        subject: REVIEW_DETAIL_PANE_COPY.persistenceFailed, identityKey: viewerKey },
        REVIEW_DETAIL_PANE_COPY.persistenceFailed, null, true)
      return saved
    },
  },
})
