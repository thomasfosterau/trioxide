import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { backup, constants, DatabaseSync, StatementSync } from 'node:sqlite';
import { pathToFileURL } from 'node:url';

const show = (error: any): unknown[] => [
  error.name,
  error.code,
  error.message,
  ...(error.errcode === undefined ? [] : [error.errcode, error.errstr]),
];

function attempt(name: string, action: () => unknown): void {
  try {
    console.log(name, action());
  } catch (error) {
    console.log(name, ...show(error));
  }
}

function statements(): void {
  const database = new DatabaseSync(':memory:');
  console.log(database, database.isOpen, database.isTransaction);
  database.exec(`
    CREATE TABLE person(id INTEGER PRIMARY KEY, name TEXT, height REAL, photo BLOB);
    INSERT INTO person VALUES (1, 'Ada', 1.65, x'0102'), (2, 'Bo', NULL, NULL);
  `);
  const some = database.prepare('SELECT id, name AS called, height + 1 FROM person p WHERE id > ?');
  console.log(some, some.sourceSQL, some.expandedSQL);
  console.log(some.all(0), some.get(1), some.get(9), some.columns(), some.expandedSQL);
  console.log(some.iterate(0).next(), [...some.iterate(0)].length, some.iterate(5).next());
  const iterator = some.iterate(0);
  console.log(iterator.next(), iterator.return!(), iterator.next());
  attempt('too many', () => some.all(1, 2));
  attempt('symbol', () => some.all(Symbol('x') as any));
  attempt('boolean', () => some.all(true as any));
  attempt('undefined', () => some.all(undefined as any));
  const insert = database.prepare('INSERT INTO person(id, name) VALUES ($id, :name)');
  console.log(insert.run({ id: 5, name: 'Cy' }), insert.run({ $id: 6, ':name': 'Di' }));
  attempt('unknown', () => insert.run({ id: 7, other: 1 }));
  insert.setAllowUnknownNamedParameters(true);
  attempt('unknown', () => insert.run({ id: 7, other: 1 }));
  insert.setAllowBareNamedParameters(false);
  attempt('bare', () => insert.run({ id: 8 }));
  attempt('twice', () => insert.run({ $id: 7 }));
  attempt('mixed', () => database.prepare('SELECT ?1 AS x, :a AS y, ? AS z').get({ a: 1 }, 2, 3));
  attempt('names', () => database.prepare('SELECT $a, :a').get({ a: 1 }));
  attempt('empty', () => database.prepare(' -- nothing').get());
  attempt('syntax', () => database.exec('SELEC 1'));
  attempt('column', () => database.prepare('SELECT nope FROM person'));
  attempt('table', () => database.prepare('SELECT 1 FROM missing'));
  attempt('no text', () => database.prepare(1 as any));
  attempt('constructor', () => new (StatementSync as any)());
  database.close();
  attempt('closed', () => some.all(0));
  attempt('closed', () => database.exec(''));
  attempt('closed', () => database.close());
  attempt('closed', () => database.isTransaction);
  database.open();
  attempt('opened', () => database.open());
  attempt('earlier', () => some.all(0));
  attempt('new', () => database.prepare('SELECT count(*) AS n FROM sqlite_schema').get());
}

function values(): void {
  const database = new DatabaseSync(':memory:');
  const echo = database.prepare('SELECT ? AS value, typeof(?) AS type');
  // Builds of Node differ on whether -(2n ** 63n) itself can be a number.
  for (const value of [1, 1.5, -0, NaN, 1e300, 5n, 1n - 2n ** 63n, 'text', 'é😀', null]) {
    attempt(String(value), () => echo.get(value, value));
  }
  attempt('bytes', () => echo.get(new Uint8Array([1, 2]), new DataView(new ArrayBuffer(2))));
  attempt('too large', () => echo.get(2n ** 63n, 1));
  const large = database.prepare('SELECT 9223372036854775807 AS large, 1 AS small, 1.5 AS part');
  attempt('large', () => large.get());
  large.setReadBigInts(true);
  attempt('large', () => large.get());
  large.setReturnArrays(true);
  attempt('large', () => large.all());
  attempt('twice', () => database.prepare('SELECT 1 AS a, 2 AS a').get());
  const options = { readBigInts: true, returnArrays: true, allowUnknownNamedParameters: true };
  const other = new DatabaseSync(':memory:', options);
  other.exec('CREATE TABLE t(a)');
  console.log(other.prepare('INSERT INTO t VALUES ($a)').run({ a: 1, b: 2 }));
  console.log(other.prepare('SELECT a FROM t').all());
  attempt('smallest', () => other.prepare('SELECT ? AS value').get(-(2n ** 63n)));
  attempt('quotes', () => new DatabaseSync(':memory:').prepare('SELECT "x" AS y').get() && 0);
  const quoted = new DatabaseSync(':memory:', { enableDoubleQuotedStringLiterals: true });
  attempt('quotes', () => quoted.prepare('SELECT "x" AS y').get());
}

function rules(): void {
  const database = new DatabaseSync(':memory:');
  database.exec(`
    CREATE TABLE a(id INTEGER PRIMARY KEY, code TEXT UNIQUE, size INT NOT NULL CHECK (size > 1));
    CREATE TABLE b(a REFERENCES a(id), n, PRIMARY KEY (a, n));
    CREATE TABLE c(n INTEGER) STRICT;
    INSERT INTO a VALUES (1, 'x', 5);
    INSERT INTO b VALUES (1, 1);
  `);
  for (const sql of [
    "INSERT INTO a VALUES (1, 'y', 5)",
    "INSERT INTO a VALUES (2, 'x', 5)",
    "INSERT INTO a VALUES (2, 'y', NULL)",
    "INSERT INTO a VALUES (2, 'y', 0)",
    'INSERT INTO b VALUES (1, 1)',
    'INSERT INTO b VALUES (9, 1)',
    "INSERT INTO c VALUES ('text')",
    'COMMIT',
  ]) {
    attempt(sql, () => database.exec(sql));
  }
  database.exec('BEGIN; DELETE FROM b');
  console.log(database.isTransaction, database.prepare('SELECT * FROM b').all());
  database.exec('ROLLBACK');
  console.log(database.isTransaction, database.prepare('SELECT * FROM b').all());
  const loose = new DatabaseSync(':memory:', { enableForeignKeyConstraints: false });
  loose.exec('CREATE TABLE a(id INTEGER PRIMARY KEY); CREATE TABLE b(a REFERENCES a(id))');
  attempt('loose', () => loose.prepare('INSERT INTO b VALUES (9)').run());
}

function queries(): void {
  const database = new DatabaseSync(':memory:');
  database.exec(`
    CREATE TABLE sale(id INTEGER PRIMARY KEY, shop TEXT, amount INT);
    CREATE INDEX shops ON sale(shop);
    CREATE VIEW total AS SELECT shop, sum(amount) AS amount FROM sale GROUP BY shop;
    CREATE TABLE log(text);
    CREATE TRIGGER logs AFTER INSERT ON sale BEGIN INSERT INTO log VALUES (new.shop || new.amount); END;
    INSERT INTO sale(shop, amount) VALUES ('north', 3), ('south', 4), ('north', 5);
  `);
  for (const sql of [
    'SELECT * FROM total ORDER BY shop',
    'SELECT text FROM log ORDER BY text',
    'SELECT id, sum(amount) OVER (ORDER BY id) AS running FROM sale',
    'WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x * 2 FROM n WHERE x < 50) SELECT x FROM n',
    "SELECT json_extract('{\"a\":[1,2]}', '$.a[1]') AS json, group_concat(shop) AS shops FROM sale",
    "SELECT date('2024-01-31', '+1 month') AS date, printf('%05.1f', 2.25) AS text, round(2.5) AS n",
    "INSERT INTO sale VALUES (1, 'x', 1) ON CONFLICT(id) DO UPDATE SET amount = 9 RETURNING *",
    'SELECT s.id, t.amount FROM sale s LEFT JOIN total t USING (shop) ORDER BY 1 LIMIT 2',
  ]) {
    attempt(sql, () => database.prepare(sql).all());
  }
}

function functions(): void {
  const database = new DatabaseSync(':memory:');
  const get = (sql: string) => () => ({ ...(database.prepare(`SELECT ${sql} AS value`).get() as object) });
  database.function('plus', (a, b) => Number(a) + Number(b));
  attempt('plus', get('plus(1, 2)'));
  attempt('plus', get('plus(1)'));
  attempt('type', get('typeof(plus(1, 2))'));
  database.function('kinds', { useBigIntArguments: true, varargs: true, deterministic: true }, (...all) =>
    all.map((one) => (one instanceof Uint8Array ? 'bytes' : typeof one)).join(),
  );
  attempt('kinds', get("kinds(1, 2.5, 'x', NULL, x'01')"));
  const results: [string, () => any][] = [
    ['nothing', () => undefined],
    ['large', () => 2n ** 62n],
    ['larger', () => 2n ** 64n],
    ['bytes', () => new Uint8Array([7])],
    ['flag', () => true],
    ['object', () => ({})],
    ['later', () => Promise.resolve(1)],
    [
      'throws',
      () => {
        throw new RangeError('own');
      },
    ],
  ];
  for (const [name, run] of results) {
    database.function(name, run);
    attempt(name, get(`${name}()`));
  }
  database.function('one', (x) => x);
  attempt('one', get('one(9223372036854775807)'));
  attempt('again', get('one(1)'));
  database.exec('CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 1), (2, 1), (3, 2)');
  database.aggregate('total_of', { start: 0, step: (total: any, value) => total + value });
  database.aggregate('joined', {
    start: () => [] as any,
    step: (list: any, value) => [...list, value],
    result: (list: any) => list.join('-'),
  });
  attempt('aggregate', get('total_of(a) FROM t WHERE 1; --'));
  attempt('groups', () => database.prepare('SELECT b, joined(a) AS all_a FROM t GROUP BY b').all());
  attempt('none', () => database.prepare('SELECT joined(a) AS a FROM t WHERE a > 5').all());
  attempt('window', () => database.prepare('SELECT total_of(a) OVER (ORDER BY a) FROM t').all());
  attempt('no name', () => (database as any).function());
  attempt('no function', () => (database as any).function('x'));
  attempt('no options', () => (database as any).function('x', 1, () => 1));
  attempt('option', () => database.function('x', { varargs: 1 } as any, () => 1));
  attempt('no start', () => database.aggregate('x', {} as any));
  attempt('no step', () => database.aggregate('x', { start: 0 } as any));
  attempt('extension', () => database.enableLoadExtension(true));
  attempt('extension', () => database.loadExtension('x'));
}

async function files(): Promise<void> {
  const folder = mkdtempSync(join(tmpdir(), 'trioxide-sqlite-'));
  const path = join(folder, 'a.db');
  const short = (value: unknown) => String(value).replace(folder, '');
  const database = new DatabaseSync(path);
  database.exec('CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)');
  const insert = database.prepare('INSERT INTO t(b) VALUES (?)');
  database.exec('BEGIN');
  for (let index = 0; index < 500; index++) insert.run('text '.repeat(200) + index);
  database.exec('COMMIT');
  console.log(short(database.location()), new DatabaseSync(':memory:').location());
  const reader = new DatabaseSync(path, { readOnly: true });
  attempt('reader', () => reader.prepare('SELECT count(*) AS n, max(b) > min(b) AS sorted FROM t').get());
  attempt('reader', () => reader.exec("INSERT INTO t(b) VALUES ('x')"));
  const url = pathToFileURL(path);
  url.search = '?mode=ro';
  attempt('url', () => new DatabaseSync(url).prepare('SELECT count(*) AS n FROM t').get());
  reader.close();
  attempt('limits', () => database.prepare('SELECT a FROM t ORDER BY a DESC LIMIT ? OFFSET ?').all(2, 1));
  attempt('changed', () => {
    const all = database.prepare('SELECT * FROM t LIMIT 1');
    database.exec('ALTER TABLE t ADD COLUMN c DEFAULT 5');
    return Object.keys(all.get() as object);
  });
  database.exec(`ATTACH '${join(folder, 'c.db')}' AS other; CREATE TABLE other.o(x INT)`);
  console.log(short(database.location('other')), database.prepare('SELECT x FROM other.o').columns());

  const copy = join(folder, 'b.db');
  const progress: boolean[] = [];
  const pages = await backup(database, copy, {
    rate: 50,
    progress: ({ totalPages, remainingPages }: any) => progress.push(remainingPages < totalPages),
  });
  console.log(pages > 100, progress.length > 1, progress.every(Boolean));
  const copied = new DatabaseSync(copy);
  console.log(copied.prepare('SELECT count(*) AS n FROM t').get());
  console.log(copied.prepare('PRAGMA integrity_check').get());
  copied.close();
  await backup(database, join(folder, 'no', 'b.db')).catch((error) => console.log(...show(error)));
  database.close();
  console.log(readFileSync(path).subarray(0, 15).toString());

  writeFileSync(join(folder, 'text'), 'not a database '.repeat(100));
  attempt('text', () => new DatabaseSync(join(folder, 'text')).prepare('SELECT * FROM x'));
  attempt('missing', () => new DatabaseSync(join(folder, 'no', 'x.db')));
  attempt('missing', () => new DatabaseSync(join(folder, 'x.db'), { readOnly: true }));
  attempt('folder', () => new DatabaseSync(folder));
  attempt('path', () => new DatabaseSync(1 as any));
  attempt('option', () => new DatabaseSync(path, { readOnly: 1 } as any));
  attempt('timeout', () => new DatabaseSync(path, { timeout: 1.5 }));
  const lazy = new DatabaseSync(path, { open: false });
  console.log(lazy.isOpen);
  attempt('lazy', () => lazy.exec(''));
  rmSync(folder, { recursive: true });
}

export async function main(): Promise<void> {
  console.log(constants);
  statements();
  values();
  rules();
  queries();
  functions();
  await files();
}
