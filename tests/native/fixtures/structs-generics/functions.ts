export type Result<T> = { ok: true; value: T } | { ok: false; error: string };
export const ok = <T>(value: T): Result<T> => ({ ok: true, value });
export const fail = <T>(error: string): Result<T> => ({ ok: false, error });

export function groupBy<T>(items: T[], key: (item: T) => string): Map<string, T[]> {
  const groups = new Map<string, T[]>();
  for (const item of items) {
    const group = groups.get(key(item));
    if (group) group.push(item);
    else groups.set(key(item), [item]);
  }
  return groups;
}

export function last<T>(items: T[]): T | undefined {
  return items.length > 1 ? last(items.slice(1)) : items[0];
}

// Each has an array of its own, once.
export function template<T>(value: T): { same: boolean; value: T } {
  const parts = ((texts: TemplateStringsArray) => texts)`one`;
  const same = seen === undefined || seen === parts;
  seen = parts;
  return { same, value };
}
let seen: TemplateStringsArray | undefined;
