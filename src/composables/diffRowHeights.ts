export class DiffRowHeights {
  private deltas = new Map<number, number>()
  private tree = new Map<number, number>()

  constructor(readonly count: number, readonly baseline: number) {}

  measure(index: number, height: number, units = 1): boolean {
    if (!Number.isFinite(height) || height <= 0 || index < 0 || index + units > this.count) return false
    const position = index + units - 1
    const delta = Math.max(0, Math.ceil(height) - this.baseline * units)
    const previous = this.deltas.get(position) ?? 0
    if (delta === previous) return false
    this.deltas.set(position, delta)
    for (let cursor = position + 1; cursor <= this.count; cursor += cursor & -cursor) {
      this.tree.set(cursor, (this.tree.get(cursor) ?? 0) + delta - previous)
    }
    return true
  }

  offset(index: number): number {
    const bounded = Math.max(0, Math.min(this.count, index))
    let result = bounded * this.baseline
    for (let cursor = bounded; cursor > 0; cursor -= cursor & -cursor) result += this.tree.get(cursor) ?? 0
    return result
  }

  indexAt(offset: number): number {
    let low = 0
    let high = this.count
    while (low < high) {
      const middle = Math.floor((low + high) / 2)
      if (this.offset(middle + 1) <= offset) low = middle + 1
      else high = middle
    }
    return Math.min(low, Math.max(0, this.count - 1))
  }
}
