import { getAsset, getAssetKeys, getRawAsset, isSea } from 'node:sea';
import { createTracing, getEnabledCategories } from 'node:trace_events';

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    const { name, code, message } = error as Error & { code?: string };
    console.log(name, code, message);
  }
}

function tracing(): void {
  attempt(() => createTracing(undefined as never));
  attempt(() => createTracing({} as never));
  attempt(() => createTracing({ categories: [] }));
  attempt(() => createTracing({ categories: [1] as never }));
  console.log(getEnabledCategories());
  const first = createTracing({ categories: ['v8', 'node.perf'] });
  const second = createTracing({ categories: ['v8', 'node'] });
  first.enable();
  first.enable();
  second.enable();
  console.log(first, getEnabledCategories(), [[[first]]]);
  first.disable();
  console.log(first.enabled, first.categories, getEnabledCategories());
  second.disable();
  console.log(getEnabledCategories());
}

function assets(): void {
  console.log(isSea());
  attempt(() => getAsset(1 as never));
  attempt(() => getAsset('a', 1 as never));
  attempt(() => getRawAsset('a'));
  attempt(() => getAssetKeys());
}

export function main(): void {
  tracing();
  assets();
}
