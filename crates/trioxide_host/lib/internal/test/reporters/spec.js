// The reporter for people: a tree of the tests, and the failures again at the end.

import { SUBTESTS_FAILED } from 'internal/test/failure';
import { colorOf, colors, formatTest, indent, SYMBOLS } from 'internal/test/reporters/format';
import { relative } from 'path';
import { Transform } from 'stream';

export class SpecReporter extends Transform {
  /** The tests that started, the last one first */
  #started = [];
  #reported = [];
  #failed = [];
  #cwd = process.cwd();

  constructor() {
    super({ writableObjectMode: true });
  }

  #describeFailures() {
    if (this.#failed.length === 0) return '';
    const results = [`\n${colorOf('test:fail')}${SYMBOLS['test:fail']}failing tests:${colors().white}\n`];
    for (const test of this.#failed) {
      if (test.file) results.push(`test at ${relative(this.#cwd, test.file)}:${test.line}:${test.column}`);
      results.push(formatTest('test:fail', test));
    }
    this.#failed = [];
    return results.join('\n');
  }

  #describeResult(type, data) {
    this.#started.shift();
    let prefix = '';
    while (this.#started.length > 0) {
      const parent = this.#started.pop();
      this.#reported.unshift(parent);
      prefix += `${indent(parent.nesting)}${SYMBOLS['arrow:right']}${parent.name}\n`;
    }
    const [last] = this.#reported;
    const hasChildren = last !== undefined && last.nesting === data.nesting && last.name === data.name;
    if (hasChildren) this.#reported.shift();
    return `${formatTest(type, data, prefix, indent(data.nesting), hasChildren, false)}\n`;
  }

  #describe({ type, data }) {
    switch (type) {
      case 'test:fail':
        if (data.details?.error?.failureType !== SUBTESTS_FAILED) this.#failed.push(data);
        return this.#describeResult(type, data);
      case 'test:pass':
        return this.#describeResult(type, data);
      case 'test:start':
        this.#started.unshift(data);
        return undefined;
      case 'test:stderr':
      case 'test:stdout':
        return data.message;
      case 'test:diagnostic': {
        const color = colorOf(data.level) || colorOf(type);
        return `${color}${indent(data.nesting)}${SYMBOLS[type]}${data.message}${colors().white}\n`;
      }
      case 'test:summary':
        return data.file === undefined ? this.#describeFailures() : undefined;
      default:
        return undefined;
    }
  }

  _transform(event, _encoding, callback) {
    callback(null, this.#describe(event));
  }

  _flush(callback) {
    callback(null, this.#describeFailures());
  }
}
