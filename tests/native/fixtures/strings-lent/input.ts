// Strings that are converted, looked up or passed on without counting them, while what runs
// meanwhile replaces the place they came from.

class Holder {
  name = 'first';
  #secret = 'hidden';
  note?: string;
  rename(name: string) {
    this.name = name;
    this.#secret = `${name}!`;
    return name;
  }
  /** Passes its own field to what replaces it. */
  passOn(visit: (own: any, self: Holder) => unknown) {
    return `${visit(this.name, this)}|${this.name}|${visit(this.#secret, this)}|${this.#secret}`;
  }
}

function untyped(value: any, holder: Holder): unknown {
  const before = value;
  holder.rename(`renamed ${String(value).length}`);
  // The old text must still be there.
  return [value, before === value, holder.name].join();
}

function optional(text: string | undefined, use: (value: any) => unknown) {
  return `${use(text)} ${text}`;
}

const noisy = {
  toString() {
    return 'noisy string';
  },
  valueOf() {
    return 7;
  },
};

const values: any[] = ['text', 1.5, null, undefined, true, 10n, noisy, [1, [2]], { toString: () => 'own' }];

function get(index: any): any {
  return values[index];
}

function conversions(log: string[]) {
  for (let index = 0; index < values.length; index++) {
    // A template takes the String that a value is; `+` takes its default primitive.
    log.push(`<${get(index)}>`, '<' + get(index) + '>', String(get(index)));
  }
  for (const make of [() => `${get('x') ?? Symbol('s') as any}`, () => '' + (Symbol('t') as any)]) {
    try {
      log.push(make());
    } catch (error) {
      log.push((error as Error).message);
    }
  }
}

function lookups(log: string[]) {
  const names = new Map<any, any>([['a', 'ay'], [1, 'one'], [noisy, 'object'], [NaN, 'not a number']]);
  const texts = new Map<string | undefined, string>([['a', 'ay'], [undefined, 'none']]);
  const seen = new Set<any>(['a', noisy]);
  const look = (key: any) => [names.get(key), names.has(key), seen.has(key)].join();
  log.push(look('a'), look(1), look(noisy), look(NaN), look('b'), look(undefined));
  const find = (key?: string) => `${texts.get(key)} ${texts.has(key)}`;
  log.push(find('a'), find(), find(['a'].join('')), find('c'));
}

/** A String that a function captured, lent to one that lets go of the function. */
function captured(log: string[]) {
  let callback: (() => unknown) | undefined;
  const make = (text: string) => {
    callback = () => {
      const show = (value: any) => {
        callback = undefined;
        return `${value} ${text.length}`;
      };
      return show(text);
    };
  };
  make(['cap', 'tured'].join(''));
  log.push(String(callback!()), String(callback));
}

export function main() {
  const log: string[] = [];
  log.push(new Holder().passOn(untyped));
  const holder = new Holder();
  log.push(optional(holder.note, (value) => typeof value));
  holder.note = ['a', 'note'].join(' ');
  log.push(optional(holder.note, (value) => {
    holder.note = undefined;
    return value;
  }));
  conversions(log);
  lookups(log);
  captured(log);
  console.log(log.join('\n'));
  return log.length;
}
