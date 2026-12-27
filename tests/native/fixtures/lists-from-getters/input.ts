// Functions that get a function which returns a list: of how many elements depends on the call.
import { comparisons, memo, remember } from './memo.js';

interface Line {
  id: string;
  price: number;
  tags: string[];
}

function cart(log: string[]) {
  const state = { lines: [] as Line[], discount: 0, search: '', page: { index: 0, size: 2 } };
  const filtered = memo(
    () => [state.lines, state.search],
    (lines, search) => {
      log.push(`filter ${lines.length}`);
      return lines.filter((line) => line.tags.some((tag) => tag.includes(search)));
    },
    { key: 'filtered', onChange: (lines) => log.push(`now ${lines.length}`) },
  );
  const sorted = remember(
    () => [filtered()],
    (count, lines) => {
      log.push(`sort ${count}`);
      return [...lines].sort((a, b) => a.price - b.price);
    },
  );
  const page = memo(
    () => {
      const { index, size } = state.page;
      return [sorted(), index, size];
    },
    (lines, index, size) => lines.slice(index * size, (index + 1) * size),
  );
  const total = remember(
    () => [sorted(), state.discount],
    (count, lines, discount) => lines.reduce((sum, line) => sum + line.price, 0) * (1 - discount) + count * 1000,
  );
  return { state, filtered, sorted, page, total };
}

// What it returns is used for more, so that stays a list.
function collect<T extends unknown[]>(get: () => [...T], out: unknown[][]): string {
  const all = get();
  out.push(all);
  return all.some((it) => it === null) ? 'null' : all.join();
}

// Lists of several lengths, and one that isn't new.
function lengths(log: string[], flag: { on: boolean }) {
  const shared: [number, number] = [1, 2];
  const either = memo(
    () => (flag.on ? [1, 2, 3] : [1]) as number[],
    (...all) => log.push(`either ${all.join()}`),
  );
  const same = memo(
    () => shared,
    (a, b) => log.push(`same ${a} ${b}`),
  );
  const none = memo(
    () => [],
    () => log.push('none'),
  );
  either();
  flag.on = !flag.on;
  either();
  same();
  shared[0] = 5;
  same();
  none();
  none();
}

function failing(log: string[]) {
  let value = NaN;
  let fails = true;
  const it = remember(
    () => [value, undefined as string | undefined],
    (count, n, text) => {
      if (fails) throw new Error(`fails ${count}`);
      return `${n} ${text} ${count}`;
    },
  );
  try {
    it();
  } catch (error) {
    log.push((error as Error).message);
  }
  fails = false;
  log.push(String(it()));
  value = 0;
  log.push(it());
  value = -0;
  log.push(it());
  log.push(it());
}

export function main(): string {
  const log: string[] = [];
  const it = cart(log);
  it.state.lines = [
    { id: 'a', price: 30, tags: ['red', 'big'] },
    { id: 'b', price: 10, tags: ['blue'] },
    { id: 'c', price: 20, tags: ['red'] },
  ];
  const show = () => log.push(`${it.page().map((line) => line.id)} ${it.total()}`);
  show();
  show();
  it.state.page = { index: 1, size: 2 };
  show();
  it.state.search = 're';
  it.state.discount = 0.5;
  show();
  it.state.page = { index: 0, size: 2 };
  show();
  it.state.lines = [...it.state.lines, { id: 'd', price: 5, tags: ['green'] }];
  show();
  const out: unknown[][] = [];
  log.push(collect(() => [1, null, 'x'], out), collect(() => [1, 'x'], out), JSON.stringify(out));
  lengths(log, { on: true });
  failing(log);
  log.push(String(comparisons()));
  return log.join('\n');
}
