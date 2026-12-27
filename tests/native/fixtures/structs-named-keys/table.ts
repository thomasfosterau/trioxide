/** Other modules import copies of this. */
export function pluck(rows: any[], key: string): any[] {
  return rows.map((row) => row[key]);
}

const total = (rows: any[], key: string) => rows.reduce((sum, row) => sum + row[key], 0);
export { total };

/** Its name is another one in the module that imports it. */
export function widest(rows: any[], key: string): number {
  let most = 0;
  for (const text of pluck(rows, key)) most = Math.max(most, String(text).length);
  return most;
}
