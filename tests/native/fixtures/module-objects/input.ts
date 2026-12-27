// Modules whose namespace objects are used, or only their exports.
import * as cycle from './cycle.js';
import { results } from './cycle-other.js';
import { groups, load, loadAny, picked } from './loads.js';
import * as passed from './passed.js';
import * as read from './read.js';

const attempt = (run: () => unknown) => {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).name;
  }
};

export async function main() {
  // Only exports are read.
  const area = read.area;
  console.log(area({ width: 2, height: 3 }), [1, 2].map(read.twice).join(), typeof read.twice);
  console.log(read.count, read.bump(), read.count, read.default, new read.Box(4).size());
  console.log((0, read.receiver).call(5), read.twice instanceof Function);
  console.log(attempt(() => ((read as any).count = 9)), attempt(() => delete (read as any).count));
  console.log(cycle.area(12), cycle.early, cycle.size({ side: 2 }), results.join('; '));
  // As an object that nothing is known of.
  const unknown = [read, passed, cycle] as any[];
  for (const module of [...unknown, ...unknown]) {
    console.log(typeof module.first, module.count, module.toString, module.constructor, module.none, module[0]);
    for (const name of ['count', 'second', '__proto__', 'size']) console.log(name, typeof module[name], name in module);
    console.log(module[Symbol.toStringTag], attempt(() => (module.count = 1)), attempt(() => (module.other = 1)));
  }
  console.log(read.bump(), unknown[0].count, cycle.unknown);
  // The object itself is used.
  console.log(Object.keys(passed).join(), passed['first'](1), passed.whole(), passed?.second?.(2));
  const { first, ...others } = passed;
  console.log(first(3), Object.keys(others).join());
  console.log(Object.keys(groups.used).join(), groups.used.label({ name: 'a' }), Object.keys(groups).join());
  console.log(picked({ name: 'b' }));
  console.log((await load()).late({ name: 'c' }), Object.keys(await load()).join());
  console.log(await loadAny('./late.js'), await loadAny('./used.js'), await loadAny('./nowhere.js'));
}
