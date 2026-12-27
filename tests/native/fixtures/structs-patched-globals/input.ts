// Assigning to a global of the language changes what the program's code calls, however it is named.

class Item {
  constructor(public name: string) {}
}

export function main() {
  const items = [new Item('a'), new Item('b')];
  const { Map: OldMap, parseInt: oldParse } = globalThis;
  globalThis.parseInt = (text: string) => oldParse(text) + 100;
  (globalThis as any)['Map'] = class extends OldMap<string, Item> {
    override get(key: string) {
      return super.get(key) ?? new Item(`no ${key}`);
    }
  };
  try {
    const found = new Map<string, Item>(items.map((it) => [it.name, it]));
    console.log(parseInt('7'), found.get('a')?.name, found.get('c')?.name);
  } finally {
    globalThis.parseInt = oldParse;
    globalThis.Map = OldMap;
  }
  console.log(parseInt('7'), new Map<string, Item>().get('c')?.name);
}
