// Tests of which the flags leave some out.

import { describe, it, test } from 'node:test';

test('apple', () => {});
test('banana', { only: true }, async (t) => {
  await t.test('banana peel', () => {});
  t.runOnly(true);
  await t.test('banana split', () => {});
  await t.test('banana bread', { only: true }, () => {});
});
describe('fruit', () => {
  it('cherry', () => {});
  it.only('date', () => {});
  describe('citrus', () => {
    it('lemon', () => {});
    it('orange', () => {});
  });
});
describe.only('vegetables', () => {
  it('carrot', () => {});
  it('leek', () => {});
});
