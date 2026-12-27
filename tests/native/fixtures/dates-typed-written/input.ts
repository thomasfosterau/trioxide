/** Dates of typed code that `console` prints and `JSON.stringify` writes. */
interface Entry {
  at: Date;
  title: string;
  until?: Date;
}

export function main(): void {
  const at = new Date(Date.UTC(2026, 11, 27, 1, 2, 3));
  const entries: Entry[] = [{ at, title: 'now' }, { at: new Date(NaN), title: 'never', until: new Date(0) }];
  console.log({ at }, entries[0], JSON.stringify({ at }), JSON.stringify(entries));
  for (const { at, until, title } of entries) console.log(title, at.getTime(), until?.toISOString());
}
