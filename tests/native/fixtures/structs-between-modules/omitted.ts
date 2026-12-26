function depths(items: number[], seen: Map<number, number>): number {
  for (const item of items) seen.set(item, (seen.get(item) ?? 0) + 1);
  return seen.size;
}

/** Callers in other modules leave `seen` out, and so never name its type. */
export function distinct(items: number[], seen: Map<number, number> | undefined = undefined): number {
  return depths(items, seen ?? new Map());
}

export function distinctTwice(items: number[]): number {
  const seen = new Map<number, number>();
  return distinct(items, seen) + distinct(items, seen);
}
