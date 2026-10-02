export function appendPendingEdge(pending: Map<string, number[]>, parent: string, childRow: number): void {
  let children = pending.get(parent)
  if (children === undefined) {
    children = []
    pending.set(parent, children)
  }
  children.push(childRow)
}
