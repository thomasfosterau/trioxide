// `SourceMap` of node:module, for source maps of version 3.

import { checkObject } from 'internal/errors';
import { provide } from 'internal/optional';

const DIGITS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

/** A copy whose lists the program can't change in the original */
function copy(payload) {
  checkObject(payload, 'payload');
  const own = { ...payload };
  for (const key of Object.keys(own)) if (Array.isArray(own[key])) own[key] = own[key].slice();
  return own;
}

/** The numbers of one mapping: five bits a digit, of which the sixth says that more follow */
function numbersOf(segment) {
  const numbers = [];
  let value = 0;
  let shift = 0;
  for (const digit of segment) {
    const bits = DIGITS.indexOf(digit);
    value += (bits & 31) << shift;
    shift += 5;
    if (bits & 32) continue;
    const size = value >>> 1;
    // With the sign's bit set, as 0 may be negative too.
    numbers.push(value & 1 ? -size | (1 << 31) : size);
    value = 0;
    shift = 0;
  }
  return numbers;
}

function addMappings(mappings, map, firstLine, firstColumn) {
  const { names, sources } = map;
  let [source, line, column, name] = [0, 0, 0, 0];
  let generatedColumn = firstColumn;
  const lines = map.mappings.split(';').map((own) => own.split(','));
  for (const [index, segments] of lines.entries()) {
    if (index > 0) generatedColumn = 0;
    for (const [at, segment] of segments.entries()) {
      if (segment === '') continue;
      const numbers = numbersOf(segment);
      // Node reads on past the end, which it takes for zeros.
      const isLast = index === lines.length - 1 && at === segments.length - 1;
      while (isLast && numbers.length < 5) numbers.push(0);
      generatedColumn += numbers[0];
      const mapping = [firstLine + index, generatedColumn];
      if (numbers.length > 1) {
        source += numbers[1];
        line += numbers[2];
        column += numbers[3];
        if (numbers.length > 4) name += numbers[4];
        mapping.push(sources[source], line, column, numbers.length > 4 ? names?.[name] : undefined);
      }
      mappings.push(mapping);
    }
  }
}

export class SourceMap {
  #payload;
  #mappings = [];
  #lineLengths;

  constructor(payload, { lineLengths } = {}) {
    this.#payload = copy(payload);
    const { sections } = this.#payload;
    if (sections) {
      for (const { map, offset } of sections) addMappings(this.#mappings, map, offset.line, offset.column);
    } else {
      addMappings(this.#mappings, this.#payload, 0, 0);
    }
    this.#mappings.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    if (Array.isArray(lineLengths) && lineLengths.length > 0) this.#lineLengths = lineLengths;
  }

  get payload() {
    return copy(this.#payload);
  }

  get lineLengths() {
    return this.#lineLengths?.slice();
  }

  /** The last mapping at or before a position, both counted from 0 */
  findEntry(lineOffset, columnOffset) {
    const isAfter = ([line, column]) => lineOffset < line || (lineOffset === line && columnOffset < column);
    let first = 0;
    let count = this.#mappings.length;
    while (count > 1) {
      const step = count >> 1;
      if (isAfter(this.#mappings[first + step])) count = step;
      else {
        first += step;
        count -= step;
      }
    }
    const entry = this.#mappings[first];
    if (entry === undefined || (first === 0 && isAfter(entry))) return {};
    const [generatedLine, generatedColumn, originalSource, originalLine, originalColumn, name] = entry;
    return { generatedLine, generatedColumn, originalSource, originalLine, originalColumn, name };
  }

  /** Where a position came from, both counted from 1 */
  findOrigin(lineNumber, columnNumber) {
    const entry = this.findEntry(lineNumber - 1, columnNumber - 1);
    if (entry.originalSource === undefined) return {};
    return {
      name: entry.name,
      fileName: entry.originalSource,
      lineNumber: entry.originalLine + lineNumber - entry.generatedLine,
      columnNumber: entry.originalColumn + columnNumber - entry.generatedColumn,
    };
  }
}

provide('module/sourceMap', SourceMap);
