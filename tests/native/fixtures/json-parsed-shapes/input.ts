// JSON whose objects have the same names, or nearly, in Latin-1 and in wider text.
const show = (text: string): string => {
  try {
    const value = JSON.parse(text);
    const names = Array.isArray(value) ? value.map((it) => (it && typeof it === 'object' ? Reflect.ownKeys(it).map(String).join('|') : '-')) : [];
    return `${JSON.stringify(value)} ${names.join(' ')}`;
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};

const texts = [
  '[{"id":1,"name":"a"},{"id":2,"name":"b"},{"id":3,"name":"c","more":[]},{"id":4}]',
  '[{"id":1,"id":2},{"id":1,"name":2,"id":3},{"id":1,"name":2,"id":3,"after":4}]',
  '[{"b":1,"1":2,"a":3,"0":4},{"b":1,"1":2,"a":3,"0":4},{"b":1,"a":2}]',
  '[{"a\\"b":1,"c":2},{"a\\"b":1,"c":2},{"a\\\\":1},{"a\\\\":2},{"\\u0061":3},{"a":4},{"":5},{"":6}]',
  '[{"a\\n":1},{"a\\n":2},{"é":1},{"é":2},{"ü":{"é":3}}]',
  '[{"__proto__":{"x":1},"y":2},{"__proto__":null,"y":3},{"toString":1,"constructor":2}]',
  '[ { "a" : { "a" : { "a" : [ { "a" : 1 } , { "a" : 2 } ] } } , "b" : { } } , { "a" : { } } ]',
  '[0,-0,7,42,-42,123456789,1234567890,12345678901234567890,1.5,-1.5e3,1E2,1e-7,0.1]',
  '["","a","\\u00e9","\\ud83d\\ude00","\\ud83d","tab\\tend","a\\/b\\\\c\\"d\\b\\f\\n\\r"]',
  '[true,false,null,{"t":true,"f":false,"n":null}]',
  '{"a":1,}',
  '{"a":1 "b":2}',
  '{"a" 1}',
  '{a:1}',
  '{',
  '{"a":',
  '{"a":1',
  '{"a',
  '["a\u0001"]',
  '["\\x"]',
  '["\\u12g4"]',
  '["\\',
  '[1,]',
  '[1 2]',
  '01',
  '1.',
  '1e',
  '-',
  'tru',
  '[1] 2',
  '',
];

export function main() {
  const out: string[] = [];
  for (let round = 0; round < 2; round++) {
    for (const text of texts) {
      // The second text has the same, but isn't Latin-1.
      out.push(show(text), show(text.replace(/^\[/, '["\u4f60\u597d",')));
    }
  }
  const seen: string[] = [];
  JSON.parse('[{"a":1.50,"b":{"a":"x","a":2}},{"a":1e1,"b":{"a":"y"}}]', function (key, value, context?: { source?: string }) {
    seen.push(`${key}:${JSON.stringify(value)}:${context?.source}`);
    return value;
  });
  out.push(seen.join(' '));
  const many = JSON.parse(`[${Array.from({ length: 300 }, (_, i) => `{"k${i}":${i},"same":"v"}`).join()}]`);
  out.push(JSON.stringify(many).length.toString(), JSON.stringify(many[299]));
  const wide = JSON.parse(`{${Array.from({ length: 100 }, (_, i) => `"k${i}":${i}`).join()}}`);
  out.push(Object.keys(wide).join(), JSON.stringify(wide, null, 1).slice(0, 40));
  const row = { 'quoted"': 1, 'new\nline': 2, plain: undefined, last: 'x', ünï: 'é', 你: '好' };
  out.push(JSON.stringify(row), JSON.stringify([row, { skipped: undefined, kept: 1 }], null, 2), JSON.stringify(row, ['last', 'plain']));
  // Parsed objects can change apart.
  const [first, second] = JSON.parse('[{"x":1,"y":[1]},{"x":1,"y":[1]}]');
  first.x = 2;
  first.y.push(2);
  first.z = 3;
  delete second.x;
  out.push(JSON.stringify([first, second]));
  for (const line of out) console.log(line);
}
