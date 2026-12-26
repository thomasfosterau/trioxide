// Values that are used where they are stored, while other code changes what they came from.

var settings = { name: 'settings', sizes: [1, 2, 3] };
var label = ['la', 'bel'].join('');
var nothing: unknown;

function show(this: unknown, ...values: unknown[]): string {
  return values.map((value) => (typeof value === 'string' ? value : JSON.stringify(value) ?? 'undefined')).join(' ');
}

class Account {
  #owner: any;
  #history: any[] = [];
  #limit: any = { value: 10 };

  constructor(owner: any) {
    this.#owner = owner;
  }

  get #latest(): any {
    this.#history = [...this.#history, 'read'];
    return this.#history[this.#history.length - 1];
  }

  replace(owner: any): any {
    const before = this.#owner;
    this.#owner = owner;
    return before;
  }

  #describe(value: any, next: any): string {
    this.#owner = { name: 'replaced' };
    return `${value.name} ${next}`;
  }

  // The field changes while its value is an argument.
  describe(): string {
    return this.#describe(this.#owner, (this.#owner = { name: 'other' }).name);
  }

  names(): unknown[] {
    return [this.#owner.name, this.#owner.address?.street, this.#limit.value === 10, this.#latest, this.#history.length];
  }

  isOwnedBy(other: any): boolean {
    return this.#owner === other || #owner in other;
  }

  // The object goes while its own private field is read.
  static last(accounts: any[]): any {
    return accounts.pop().#owner.name;
  }

  static missing(value: any): string {
    try {
      return value.#owner.name;
    } catch (error) {
      return (error as Error).message;
    }
  }
}

function makeClass(tag: string): any {
  return class {
    #tag = tag + '!';
    read(other: any): string {
      return other.#tag;
    }
  };
}

// Each iteration gives the variables new values, so they aren't only assigned once.
function looped(): string[] {
  const seen: string[] = [];
  const later: (() => unknown)[] = [];
  for (let index = 0; index < 3; index++) {
    var current = { index };
    later.push(() => current);
    seen.push(show(current, (() => current.index)()));
  }
  seen.push(show(...later.map((it) => it())));
  return seen;
}

function early(): string {
  const read = () => value;
  const before = read();
  const both = (first: unknown, second: unknown) => show(first, second);
  const result = both(read(), before);
  var value = { late: true };
  return `${result} ${both(read(), before)}`;
}

// Waits with a variable that gets its value meanwhile.
async function waits(): Promise<string> {
  const pair = async (first: unknown, second: Promise<unknown>) => show(first, await second);
  return show(tardy, await pair(tardy, Promise.resolve(1)), tardy);
}

function* steps(): Generator<unknown, string, unknown> {
  return show(tardy, yield 1, tardy);
}
const stepping = steps();
stepping.next();
const waiting = waits();
var tardy = { is: 'here' };

function texts(prefix: string, optional?: string): string {
  let text = prefix + '-' + prefix;
  const pass = (value: any, change: any): string => `${value}|${change}`;
  const first = pass(text, (text = text + '+'));
  const second = pass(text, optional);
  optional = optional === undefined ? undefined : optional + '?';
  const kept: any[] = [text, optional];
  text = 'gone';
  return [first, second, pass(kept[0], kept[1]), pass(text, optional)].join(' ');
}

function lists(): string {
  const list: any[] = [{ id: 1 }, { id: 2 }];
  const ids: unknown[] = [];
  for (const item of list) {
    if (list.length < 4) list.push({ id: list.length + 1 });
    ids.push(item.id);
  }
  // An iterator of its own.
  const other: any = [1, 2];
  other[Symbol.iterator] = function* () {
    yield 'own';
  };
  return show(ids, [...other], Object.keys({ a: 1, b: 2 }), Object.entries('ab'));
}

// Objects made after what holds them, which can lead back to it later.
function cycles(): string {
  let last: any;
  for (let index = 0; index < 200; index++) {
    const node: any = { index };
    node.children = [];
    node.options = { deep: {} };
    node.options.deep.children = node.children;
    if (index % 2) node.children.push(node);
    if (index % 3 === 0) node.options.deep.up = node.options;
    if (last && index % 5 === 0) node.options.last = last;
    last = node;
  }
  // Itself, while it is being changed.
  last.children.push(last.children);
  last.children.pop();
  return show(last.index, last.children[0] === last, last.options.deep.children === last.children, Object.keys(last.options));
}

export async function main(): Promise<void> {
  console.log(show(settings, label, nothing), (() => settings.sizes.length)());
  const account = new Account({ name: 'first', address: { street: 'Main' } });
  console.log(account.names(), account.names());
  console.log(account.replace({ name: 'second' }).name, account.describe(), account.names());
  console.log(account.isOwnedBy({}), account.isOwnedBy(account));
  console.log(Account.last([new Account({ name: ['po', 'pped'].join('') })]), Account.missing({}), '/', Account.missing(null));
  const [One, Two] = [makeClass('one'), makeClass('two')];
  console.log(new One().read(new One()), new Two().read(new Two()));
  try {
    new One().read(new Two());
  } catch (error) {
    console.log((error as Error).message);
  }
  console.log(looped(), early());
  console.log(await waiting, stepping.next(2).value);
  console.log(texts('a'), texts('b', ['c', 'd'].join('')));
  console.log(lists(), cycles());
}
