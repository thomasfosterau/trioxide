// Unions of literals: variables, parameters, results, lists, Maps and Sets that only ever hold
// some texts of the program.
type Status = 'idle' | 'loading' | 'ready' | 'failed';
type Event = 'fetch' | 'resolve' | 'reject' | 'reset';

function next(status: Status, event: Event): Status {
  switch (status) {
    case 'idle':
      return event === 'fetch' ? 'loading' : status;
    case 'loading':
      return event === 'resolve' ? 'ready' : event === 'reject' ? 'failed' : status;
    case 'ready':
    case 'failed':
      return event === 'reset' ? 'idle' : event === 'fetch' ? 'loading' : status;
  }
}

const EVENTS: Event[] = ['fetch', 'resolve', 'fetch', 'reject', 'reset', 'reset', 'fetch'];

function machine(): void {
  let status: Status = 'idle';
  let changes = 0;
  const seen: Status[] = [];
  for (const event of EVENTS) {
    const before = status;
    status = next(status, event);
    if (before !== status) changes++;
    seen.push(status);
  }
  console.log(status, changes, seen.join('>'), seen.length, seen);
  console.log(`${status}!`, status + '?', status.length, status.toUpperCase(), status.charCodeAt(1), status[0]);
  console.log(seen.indexOf('failed'), seen.includes('idle'), seen.lastIndexOf('loading'), [...seen].sort().join());
  console.log(JSON.stringify(seen), JSON.stringify({ status, seen }), typeof status);
}

// What may be missing.
function find(name: string): 'left' | 'right' | undefined {
  if (name.startsWith('l')) return 'left';
  if (name.startsWith('r')) return 'right';
}

function missing(): void {
  const found = find('lx');
  const other = find('rx');
  const none = find('x');
  console.log(found, other, none, found === other, none === undefined, none ?? 'neither', found || 'none', none && 'some');
  console.log(found?.length, none?.length, none?.toUpperCase(), String(none), `${none}`);
  let side: 'left' | 'right' | undefined;
  console.log(side);
  side = found;
  if (side) console.log('has', side);
  const sides = [found, none, other];
  console.log(sides, sides.join('-'), sides.indexOf(undefined), JSON.stringify(sides));
}

// Looking for a String that comes from elsewhere, which no literal needs to be.
const DIRECTIONS = ['north', 'east', 'south', 'west'] as const;
type Direction = (typeof DIRECTIONS)[number];

function isDirection(text: string): text is Direction {
  return (DIRECTIONS as readonly string[]).includes(text);
}

function turn(direction: Direction, by = 1): Direction {
  return DIRECTIONS[(DIRECTIONS.indexOf(direction) + by) % DIRECTIONS.length];
}

function directions(): void {
  const given = ['no', 'rth'].join('');
  console.log(isDirection(given), isDirection(given.slice(1)), isDirection(''), DIRECTIONS.indexOf(given.slice(0, 5) as Direction));
  console.log(turn('north'), turn(turn('west', 3), 2));
  const past = DIRECTIONS[7];
  console.log(past, DIRECTIONS.at(-1), DIRECTIONS.map((it) => it[0]).join(''), DIRECTIONS.filter((it) => it > 'f'));
  console.log(DIRECTIONS.find((it) => it.endsWith('th')), DIRECTIONS.some((it) => it === 'west'), DIRECTIONS.reduce((all, it) => all + it.length, 0));
}

// A guard lets any String in, which makes these Strings too.
const COLOURS = ['red', 'green'] as const;
type Colour = (typeof COLOURS)[number];
const isColour = (text: string): text is Colour => (COLOURS as readonly string[]).includes(text);
const other = (colour: Colour): Colour => COLOURS[1 - COLOURS.indexOf(colour)];

function guarded(names: string[]): void {
  for (const name of names) console.log(isColour(name) ? other(name) : 'none');
}

// Keys and values.
function collections(): void {
  const counts = new Map<Status, number>();
  const last = new Map<string, Event>();
  const kinds = new Set<Event>();
  let status: Status = 'idle';
  for (const event of EVENTS) {
    status = next(status, event);
    counts.set(status, (counts.get(status) ?? 0) + 1);
    last.set(status + event.length, event);
    kinds.add(event);
  }
  console.log([...counts.keys()].join(), counts.get('ready'), counts.has('failed'), counts.size, counts);
  for (const [key, count] of counts) console.log(key, count);
  console.log([...last.values()], last.get('loading5'), last.get('none'), kinds, kinds.has('resolve'), kinds.delete('reset'), kinds.size);
}

// Those that functions keep and change.
function keep(): () => string {
  let mode: 'on' | 'off' = 'off';
  let turns = 0;
  return () => {
    mode = mode === 'on' ? 'off' : 'on';
    turns++;
    return `${mode}${turns}`;
  };
}

// Those that also get other Strings stay Strings.
function mixed(names: string[]): string {
  let current = 'first';
  for (const name of names) if (name.length > 3) current = name;
  return current;
}

// Order of evaluation.
function order(): void {
  let state: 'a' | 'b' | 'c' = 'a';
  const change = (): 'b' | 'c' => (state = state === 'b' ? 'c' : 'b');
  console.log(state === change(), [state, change(), state], state);
  const list: ('x' | 'y')[] = ['x', 'y', 'x'];
  let which: 'x' | 'y' = 'y';
  const both = [which, (which = 'x'), which];
  console.log(both, list[0] === which, list.length, list.pop(), list.shift(), list);
  list[3] = 'y';
  console.log(list, list[1], 1 in list);
}

function compare(a: number, b: number, by: 'asc' | 'desc' = 'asc'): number {
  return by === 'asc' ? a - b : b - a;
}

class Light {
  #color: 'red' | 'green' | 'amber' = 'red';
  static readonly ORDER = { red: 'green', green: 'amber', amber: 'red' } as const;
  get color(): 'red' | 'green' | 'amber' {
    return this.#color;
  }
  change(): this {
    this.#color = Light.ORDER[this.#color];
    return this;
  }
}

export function main(): void {
  machine();
  missing();
  directions();
  guarded('red,blue,green'.split(','));
  collections();
  const toggle = keep();
  console.log(toggle(), toggle(), toggle());
  console.log(mixed(['a', 'long', 'b']), mixed([]));
  order();
  console.log([3, 1, 2].sort((a, b) => compare(a, b)), [3, 1, 2].sort((a, b) => compare(a, b, 'desc')));
  const light = new Light();
  console.log(light.color, light.change().color, light.change().color, light.change().color);
}
