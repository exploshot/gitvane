import { MAX_BYTE } from '@/constants/diff'

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

export function isByte(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_BYTE
}

export function isByteArray(value: unknown): value is number[] {
  return Array.isArray(value) && value.every(isByte)
}
