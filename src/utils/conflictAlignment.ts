import { CONFLICT_ALIGNMENT_CELL_BUDGET, EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK } from '@/constants/conflict'

export interface AlignedPair {
  left: number
  right: number
}

export interface Alignment {
  pairs: AlignedPair[]
  complete: boolean
}

export function alignEqualWithBudget<T>(left: readonly T[], right: readonly T[]): Alignment {
  let prefix = EMPTY_COUNT
  while (prefix < left.length && prefix < right.length && left[prefix] === right[prefix]) prefix++
  let leftEnd = left.length
  let rightEnd = right.length
  while (leftEnd > prefix && rightEnd > prefix
    && left[leftEnd - FIRST_LINE_NUMBER] === right[rightEnd - FIRST_LINE_NUMBER]) {
    leftEnd--
    rightEnd--
  }
  const leftLength = leftEnd - prefix
  const rightLength = rightEnd - prefix
  const pairs: AlignedPair[] = Array.from({ length: prefix }, (_, index) => ({ left: index, right: index }))
  if ((leftLength + FIRST_LINE_NUMBER) * (rightLength + FIRST_LINE_NUMBER) > CONFLICT_ALIGNMENT_CELL_BUDGET) {
    for (let index = EMPTY_COUNT; index < left.length - leftEnd; index++) {
      pairs.push({ left: leftEnd + index, right: rightEnd + index })
    }
    return { pairs, complete: false }
  }
  const lengths = Array.from({ length: leftLength + FIRST_LINE_NUMBER },
    () => new Uint32Array(rightLength + FIRST_LINE_NUMBER))
  for (let leftIndex = leftLength - FIRST_LINE_NUMBER; leftIndex >= EMPTY_COUNT; leftIndex--) {
    for (let rightIndex = rightLength - FIRST_LINE_NUMBER; rightIndex >= EMPTY_COUNT; rightIndex--) {
      lengths[leftIndex]![rightIndex] = left[prefix + leftIndex] === right[prefix + rightIndex]
        ? lengths[leftIndex + FIRST_LINE_NUMBER]![rightIndex + FIRST_LINE_NUMBER]! + FIRST_LINE_NUMBER
        : Math.max(lengths[leftIndex + FIRST_LINE_NUMBER]![rightIndex]!, lengths[leftIndex]![rightIndex + FIRST_LINE_NUMBER]!)
    }
  }
  let leftIndex = EMPTY_COUNT
  let rightIndex = EMPTY_COUNT
  while (leftIndex < leftLength && rightIndex < rightLength) {
    if (left[prefix + leftIndex] === right[prefix + rightIndex]) {
      pairs.push({ left: prefix + leftIndex++, right: prefix + rightIndex++ })
    } else if (lengths[leftIndex + FIRST_LINE_NUMBER]![rightIndex]!
      >= lengths[leftIndex]![rightIndex + FIRST_LINE_NUMBER]!) {
      leftIndex++
    } else {
      rightIndex++
    }
  }
  for (let index = EMPTY_COUNT; index < left.length - leftEnd; index++) {
    pairs.push({ left: leftEnd + index, right: rightEnd + index })
  }
  return { pairs, complete: true }
}

export function alignEqual<T>(left: readonly T[], right: readonly T[]): AlignedPair[] {
  return alignEqualWithBudget(left, right).pairs
}

export function textLines(text: string): string[] {
  const lines = text.split(LINE_BREAK)
  if (text.endsWith(LINE_BREAK)) lines.pop()
  return lines
}
