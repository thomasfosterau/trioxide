// Functions that only get known names of properties, whose rows can then be structs.

const rows: any[] = [];
for (let index = 0; index < 20; index++) {
  rows.push({ id: index, city: `c${index % 3}`, amount: (index * 7) % 5 });
}

function groupBy(list: any[], key: string) {
  return list.reduce((groups, row) => {
    const name = row[key];
    (groups[name] = groups[name] || []).push(row);
    return groups;
  }, {});
}

const by = (key: string, direction: number) => (a: any, b: any) =>
  a[key] < b[key] ? -direction : a[key] > b[key] ? direction : 0;

function sortBy(list: any[], key: string) {
  return [...list].sort(by(key, 1));
}

function sumOf(list: any[], key: string) {
  let sum = 0;
  for (const row of list) sum += row[key];
  return sum;
}

export function main(): string {
  const groups = groupBy(rows, 'city');
  const cities = Object.keys(groups).map((key) => `${key}:${sumOf(groups[key], 'amount')}`);
  const sorted = [...sortBy(rows, 'amount'), ...sortBy(rows, 'city')].map((row) => row.id);
  return `${cities.join()} ${sorted.join()} ${sumOf(rows, 'id')}`;
}
