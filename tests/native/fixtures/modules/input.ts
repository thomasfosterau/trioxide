/** The order in which modules run, and what `import()` gives for those that can't. */
import { log } from './log.js';

async function attempt(name: string, load: () => Promise<unknown>) {
  try {
    const found = await load();
    console.log(name, Object.keys(found as object).join(' '));
  } catch (error) {
    console.log(name, (error as Error).name, (error as { code?: string }).code);
  }
}

export async function main() {
  // Node only looks at them before it has loaded the module.
  await attempt('unknown attribute', () => import('./broken-star-a.js', { with: { kind: 'x' } }));

  // Those that don't depend on a module with `await` don't wait for it.
  await import('./waits-first.js');
  console.log(log.splice(0).join(', '));

  // Nothing of a graph runs if it can't be linked, or a file is missing.
  await attempt('no export', () => import('./broken-no-export.js'));
  await attempt('ambiguous', () => import('./broken-ambiguous.js'));
  await attempt('missing', () => import('./broken-missing.js'));
  await attempt('syntax', () => import('./broken-syntax.js'));
  await attempt('through another', () => import('./broken-through.js'));
  await attempt('no file', () => import('./broken-nowhere.js' as string));
  console.log(log.length);

  // One that throws is remembered.
  const errors = new Set<unknown>();
  for (let i = 0; i < 2; i++) {
    await import('./throws.js').catch((error) => errors.add(error));
  }
  console.log(errors.size, log.splice(0).join(', '));

  const file: string = './other.js';
  const bad: unknown[] = [null, 1, { with: 1 }, { with: { type: 1 } }];
  for (const options of bad) await attempt('options', () => import('./log.js', options as ImportCallOptions));
  await attempt('none', () => import('./log.js', { with: {} }));
  console.log(file.length);
}
