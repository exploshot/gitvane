import type { IconName } from '@/constants/shell'

export const CANVAS_ARIA = {
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  zoomToFit: 'Fit to view',
  zoomPercent: (percent: number) => `Zoom ${percent}%`,
  minimapToggle: 'Toggle overview map',
} as const

export const CANVAS_ICONS = {
  zoomIn: 'zoomIn', zoomOut: 'zoomOut', fit: 'scanSearch', minimap: 'layers',
  addNode: 'plus', autoLayout: 'listOrdered',
} as const satisfies Record<string, IconName>

export const CANVAS_EDGE_LABEL = { height: 18, radius: 9, characterWidth: 7, padding: 12 } as const
export const CANVAS_ARROW = { viewBox: '0 0 10 10', path: 'M 0 0 L 10 5 L 0 10 z', refX: 9, refY: 5, size: 5 } as const

export const CANVAS_KEYBOARD = { panStep: 48, zoomFactor: 1.2, fitKey: '0' } as const

export const CANVAS_MINIMAP_PRIORITY = ['primary', 'secondary', 'skim'] as const
export const CANVAS_MINIMAP = { width: 180, height: 120, dotSize: 2, maxNodes: 400 } as const
export const CANVAS_OVERLAY_INSET = 12
