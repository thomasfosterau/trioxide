// The reporter that writes the XML of JUnit.

import { hostname } from 'os';
import { inspect } from 'util';

const escapeContent = (text = '') => text.replace(/&/g, '&amp;').replace(/</g, '&lt;');
const escapeAttribute = (text = '') => escapeContent(text.replace(/\n/g, '').replace(/"/g, '&quot;'));
const escapeComment = (text = '') => text.replace(/--/g, '&#45;&#45;');

function toXml(tree) {
  if (typeof tree === 'string') return `${escapeContent(tree)}\n`;
  const { tag, attrs, nesting, children, comment } = tree;
  const indent = '\t'.repeat(nesting + 1);
  if (comment) return `${indent}<!-- ${escapeComment(comment)} -->\n`;
  const attributes = Object.entries(attrs).map(([key, value]) => `${key}="${escapeAttribute(String(value))}"`);
  const start = `${indent}<${tag} ${attributes.join(' ')}`;
  if (!children?.length) return `${start}/>\n`;
  return `${start}>\n${children.map(toXml).join('')}${indent}</${tag}>\n`;
}

const holds = (node, tag, count) => node?.children?.some((child) => child.tag === tag) || node?.attrs?.[count];

/** Tells how a test ended, which only `started` knows of until then. */
function finish(test, { type, data }) {
  const { attrs, children } = test;
  const nesting = data.nesting + 1;
  attrs.time = (data.details.duration_ms / 1000).toFixed(6);
  const inner = children.filter((child) => child.comment == null);
  if (inner.length > 0) {
    test.tag = 'testsuite';
    Object.assign(attrs, {
      disabled: 0,
      errors: 0,
      tests: inner.length,
      failures: children.filter((child) => holds(child, 'failure', 'failures')).length,
      skipped: children.filter((child) => holds(child, 'skipped', 'skipped')).length,
      hostname: hostname(),
    });
    return;
  }
  test.tag = 'testcase';
  attrs.classname = data.classname ?? 'test';
  if (data.skip) children.push({ nesting, tag: 'skipped', attrs: { type: 'skipped', message: data.skip } });
  if (data.todo) children.push({ nesting, tag: 'skipped', attrs: { type: 'todo', message: data.todo } });
  if (type === 'test:fail') {
    const error = data.details?.error;
    const message = error?.message ?? '';
    children.push({
      nesting,
      tag: 'failure',
      attrs: { type: error?.failureType || error?.code, message },
      children: [inspect(error, { colors: false, breakLength: Infinity })],
    });
    attrs.failure = message;
  }
}

export async function* junit(source) {
  yield '<?xml version="1.0" encoding="utf-8"?>\n';
  yield '<testsuites>\n';
  let suite = null;
  const roots = [];
  const start = ({ name, nesting }) => {
    const test = { attrs: { name }, nesting, parent: suite, children: [] };
    (suite?.children ?? roots).push(test);
    suite = test;
  };
  for await (const event of source) {
    const { type, data } = event;
    if (type === 'test:start') {
      start(data);
    } else if (type === 'test:pass' || type === 'test:fail') {
      if (!suite) start({ name: 'root', nesting: 0 });
      if (suite.attrs.name !== data.name || suite.nesting !== data.nesting) start(data);
      const test = suite;
      if (test.nesting === data.nesting) suite = test.parent;
      finish(test, event);
    } else if (type === 'test:diagnostic') {
      (suite?.children ?? roots).push({ nesting: data.nesting, comment: data.message });
    }
  }
  for (const root of roots) yield toXml(root);
  yield '</testsuites>\n';
}
