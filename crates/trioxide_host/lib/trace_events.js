// `node:trace_events`: which categories are on. Compiled programs write no traces.

import { checkObject, codedError, invalidArgumentType } from 'internal/errors';
import { formatWithOptions, inspect } from 'util';

const enabled = new Set();

class Tracing {
  #categories;
  #isEnabled = false;

  constructor(categories) {
    this.#categories = categories;
  }

  enable() {
    if (this.#isEnabled) return;
    this.#isEnabled = true;
    enabled.add(this);
    if (enabled.size > 10) {
      process.emitWarning(
        'Possible trace_events memory leak detected. There are more than 10 enabled Tracing objects.',
      );
    }
  }

  disable() {
    this.#isEnabled = false;
    enabled.delete(this);
  }

  get enabled() {
    return this.#isEnabled;
  }

  get categories() {
    return this.#categories.join(',');
  }

  [inspect.custom](depth) {
    if (typeof depth === 'number' && depth < 0) return this;
    return `Tracing ${formatWithOptions({}, { enabled: this.enabled, categories: this.categories })}`;
  }
}

export function createTracing(options) {
  checkObject(options, 'options');
  const { categories } = options;
  if (!Array.isArray(categories)) {
    throw invalidArgumentType('options.categories', 'an instance of Array', categories);
  }
  categories.forEach((category, index) => {
    if (typeof category !== 'string') {
      throw invalidArgumentType(`options.categories[${index}]`, 'of type string', category);
    }
  });
  if (categories.length === 0) {
    throw codedError(TypeError, 'ERR_TRACE_EVENTS_CATEGORY_REQUIRED', 'At least one category is required');
  }
  return new Tracing(categories);
}

export function getEnabledCategories() {
  const all = new Set([...enabled].flatMap((tracing) => tracing.categories.split(',')));
  return all.size > 0 ? [...all].sort().join(',') : undefined;
}

export default { createTracing, getEnabledCategories };
