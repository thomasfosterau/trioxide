// The reporter that writes a character for each test.

import { colors, formatTest } from 'internal/test/reporters/format';

const lineLength = () => Math.max(process.stdout.columns ?? 20, 20);

export async function* dot(source) {
  const { green, red, reset, white } = colors();
  let count = 0;
  let columns = lineLength();
  const failed = [];
  for await (const { type, data } of source) {
    if (type === 'test:pass') yield `${green}.${reset}`;
    if (type === 'test:fail') {
      yield `${red}X${reset}`;
      failed.push(data);
    }
    if ((type === 'test:fail' || type === 'test:pass') && ++count === columns) {
      yield '\n';
      columns = lineLength();
      count = 0;
    }
  }
  yield '\n';
  if (failed.length > 0) {
    yield `\n${red}Failed tests:${white}\n\n`;
    for (const test of failed) yield formatTest('test:fail', test);
  }
}
