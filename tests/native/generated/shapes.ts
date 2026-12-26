// Objects that only their properties tell apart, and default values for unions.
type Result = { value: number } | { error: string; code: number };

function read(result: Result): number {
  return 'error' in result ? result.error.length + result.code : result.value;
}

interface Box {
  size: number;
}

function size(options: { box?: string | Box }): number {
  const { box = 'none' } = options;
  return typeof box === 'string' ? box.length : box.size;
}

class Cache {
  box: string | Box | undefined;
  get(count: number): string | Box {
    return (this.box ??= count > 1 ? { size: count } : 'one');
  }
}

export function main(count: number): number {
  const results: Result[] = [];
  for (let index = 0; index < count; index++) {
    results.push(index % 2 ? { value: index } : { error: 'even', code: index });
  }
  const box = new Cache().get(count);
  let sum = size({ box }) + size({});
  for (const result of results) sum += read(result);
  return sum;
}
