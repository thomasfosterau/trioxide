// JSON.parse produces values trioxide knows nothing about; JSON.stringify reads its argument.

interface Settings {
  width: number;
}

export function main(): void {
  const settings: Settings = JSON.parse('{"width": "wide"}');
  // TypeScript believes the annotation; the value is a string.
  console.log(settings.width /*@declared number*/, typeof settings.width);
  const text = JSON.stringify({ a: 1 });
  console.log(text /*@declared string*/);
  // Both call the functions they get with any values.
  const callbacks = {
    write: (key: string, value: unknown) => (key === 'n' ? 'x' : value),
    revive: (key: string, value: unknown) => (key === 'n' ? 1 : value),
  };
  console.log(JSON.stringify({ n: 4, m: 5 }, callbacks.write));
  console.log(JSON.parse('{"n":4,"m":"y"}', callbacks.revive).m);
}
