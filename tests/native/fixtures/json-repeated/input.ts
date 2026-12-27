// Strings that JSON repeats share memory, and must still be apart from ones that only look alike
// and from what the program makes of them.
interface Row {
  id: number;
  status: string;
  place: string;
  note: string;
}
const names = ['open', 'closed', 'opem', 'aaaaaaaabaaaaaaaa', 'aaaaaaaacaaaaaaaa', 'é', 'e', '', 'o'];
const text = (last: string): string => {
  const rows: Row[] = [];
  for (let id = 0; id < 600; id++) {
    rows.push({ id, status: names[id % names.length], place: names[(id * 7) % 5], note: `n${id % 300}${last}` });
  }
  return JSON.stringify(rows);
};
const hash = (all: string): number => {
  let sum = 0;
  for (let index = 0; index < all.length; index++) sum = (sum * 31 + all.charCodeAt(index)) | 0;
  return sum;
};

export function main(): void {
  // With a character above U+00FF, all of the text takes two bytes per unit.
  for (const last of ['', '\u{1F600}']) {
    const typed: Row[] = JSON.parse(text(last));
    const any: any = JSON.parse(text(last));
    console.log(hash(JSON.stringify(typed)), hash(JSON.stringify(any)), JSON.stringify(typed) === text(last));
    // What is added to one doesn't reach the others.
    for (let index = 0; index < 18; index++) {
      typed[index].status += '!';
      any[index].status += '?';
      any[index].place = any[index].place.toUpperCase();
    }
    console.log(typed[0].status, typed[9].status, typed[18].status, typed[27].status, hash(JSON.stringify(typed)));
    console.log(any[0].status, any[9].status, any[18].status, any[27].status, hash(JSON.stringify(any)));
    const counts = new Map<string, number>();
    for (const row of typed) counts.set(row.status, (counts.get(row.status) ?? 0) + 1);
    console.log([...counts].map(([name, count]) => `${name}=${count}`).join(' '));
    const kinds: Record<string, number> = {};
    for (const row of any) kinds[row.place] = (kinds[row.place] ?? 0) + 1;
    console.log(kinds);
  }
}
