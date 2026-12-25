// zlib's own formats in node:zlib.

import { invalidArgumentType } from 'internal/errors';
import { Handle, ZlibBase, bytesOf, inherit, oneStep, optionalNumber } from 'internal/zlib/base';
import { constants } from 'internal/zlib/constants';
import { deflater, inflater } from 'native:deflate';

const GZIP_BITS = 16;
const { Z_DEFAULT_WINDOWBITS, Z_MAX_WINDOWBITS, Z_MIN_WINDOWBITS } = constants;

/** What makes the codec of each mode, from the size of its window and the other options. */
const codecs = {
  [constants.DEFLATE]: (bits, ...rest) => deflater(bits, ...rest),
  [constants.GZIP]: (bits, ...rest) => deflater(bits + GZIP_BITS, ...rest),
  [constants.DEFLATERAW]: (bits, ...rest) => deflater(-bits, ...rest),
  [constants.INFLATE]: (bits, level, memLevel, strategy, dictionary) => inflater(0, bits, dictionary),
  [constants.INFLATERAW]: (bits, level, memLevel, strategy, dictionary) => inflater(1, bits, dictionary),
  [constants.GUNZIP]: (bits, level, memLevel, strategy, dictionary) => inflater(2, bits, dictionary),
  [constants.UNZIP]: (bits, level, memLevel, strategy, dictionary) => inflater(3, bits, dictionary),
};
const fromHeader = [constants.INFLATE, constants.GUNZIP, constants.UNZIP];

const checkLevel = (level, name) =>
  optionalNumber(level, name, constants.Z_MIN_LEVEL, constants.Z_MAX_LEVEL, constants.Z_DEFAULT_COMPRESSION);
const checkStrategy = (strategy, name) =>
  optionalNumber(strategy, name, constants.Z_DEFAULT_STRATEGY, constants.Z_FIXED, constants.Z_DEFAULT_STRATEGY);

function readDictionary(dictionary) {
  if (dictionary === undefined) return undefined;
  const bytes = bytesOf(dictionary);
  if (bytes) return bytes;
  throw invalidArgumentType(
    'options.dictionary', 'an instance of Buffer, TypedArray, DataView, or ArrayBuffer', dictionary,
  );
}

const kindOf = (mode) => ({
  mode,
  flushes: constants.Z_BLOCK,
  flush: constants.Z_NO_FLUSH,
  finishFlush: constants.Z_FINISH,
  fullFlush: constants.Z_FULL_FLUSH,
  create(options) {
    let bits;
    if (fromHeader.includes(mode) && !options?.windowBits) {
      bits = 0;
    } else {
      const least = Z_MIN_WINDOWBITS + (mode === constants.GZIP ? 1 : 0);
      bits = optionalNumber(
        options?.windowBits, 'options.windowBits', least, Z_MAX_WINDOWBITS, Z_DEFAULT_WINDOWBITS,
      );
    }
    const level = checkLevel(options?.level, 'options.level');
    const memLevel = optionalNumber(
      options?.memLevel, 'options.memLevel', constants.Z_MIN_MEMLEVEL, constants.Z_MAX_MEMLEVEL,
      constants.Z_DEFAULT_MEMLEVEL,
    );
    const strategy = checkStrategy(options?.strategy, 'options.strategy');
    const dictionary = readDictionary(options?.dictionary);
    const handle = new Handle(codecs[mode](bits, level, memLevel, strategy, dictionary));
    return { handle, level, strategy };
  },
});

export function Zlib(options, kind) {
  const { handle, level, strategy } = kind.create(options);
  ZlibBase.call(this, options, kind, handle);
  this._level = level;
  this._strategy = strategy;
  this._mode = kind.mode;
}
inherit(Zlib, ZlibBase);

Zlib.prototype.params = function params(level, strategy, callback) {
  checkLevel(level, 'level');
  checkStrategy(strategy, 'strategy');
  if (this._level === level && this._strategy === strategy) return process.nextTick(callback);
  // What was written before still has the old ones.
  return this.flush(constants.Z_SYNC_FLUSH, (error) => {
    if (!error && !this.destroyed && this._handle) {
      this._handle.params(level);
      this._level = level;
      this._strategy = strategy;
    }
    callback?.(error);
  });
};

const kinds = {
  deflate: kindOf(constants.DEFLATE),
  inflate: kindOf(constants.INFLATE),
  gzip: kindOf(constants.GZIP),
  gunzip: kindOf(constants.GUNZIP),
  deflateRaw: kindOf(constants.DEFLATERAW),
  inflateRaw: kindOf(constants.INFLATERAW),
  unzip: kindOf(constants.UNZIP),
};

export function Deflate(options) {
  if (!(this instanceof Deflate)) return new Deflate(options);
  Zlib.call(this, options, kinds.deflate);
}
inherit(Deflate, Zlib);

export function Inflate(options) {
  if (!(this instanceof Inflate)) return new Inflate(options);
  Zlib.call(this, options, kinds.inflate);
}
inherit(Inflate, Zlib);

export function Gzip(options) {
  if (!(this instanceof Gzip)) return new Gzip(options);
  Zlib.call(this, options, kinds.gzip);
}
inherit(Gzip, Zlib);

export function Gunzip(options) {
  if (!(this instanceof Gunzip)) return new Gunzip(options);
  Zlib.call(this, options, kinds.gunzip);
}
inherit(Gunzip, Zlib);

/** zlib has no raw windows of 256 bytes. */
function widen(options) {
  if (options?.windowBits === 8) options.windowBits = 9;
  return options;
}

export function DeflateRaw(options) {
  if (!(this instanceof DeflateRaw)) return new DeflateRaw(options);
  Zlib.call(this, widen(options), kinds.deflateRaw);
}
inherit(DeflateRaw, Zlib);

export function InflateRaw(options) {
  if (!(this instanceof InflateRaw)) return new InflateRaw(options);
  Zlib.call(this, options, kinds.inflateRaw);
}
inherit(InflateRaw, Zlib);

export function Unzip(options) {
  if (!(this instanceof Unzip)) return new Unzip(options);
  Zlib.call(this, options, kinds.unzip);
}
inherit(Unzip, Zlib);

const { create } = kinds.deflateRaw;
kinds.deflateRaw.create = (options) => create(widen(options));

export const [deflate, deflateSync] = oneStep(Deflate, kinds.deflate);
export const [inflate, inflateSync] = oneStep(Inflate, kinds.inflate);
export const [gzip, gzipSync] = oneStep(Gzip, kinds.gzip);
export const [gunzip, gunzipSync] = oneStep(Gunzip, kinds.gunzip);
export const [deflateRaw, deflateRawSync] = oneStep(DeflateRaw, kinds.deflateRaw);
export const [inflateRaw, inflateRawSync] = oneStep(InflateRaw, kinds.inflateRaw);
export const [unzip, unzipSync] = oneStep(Unzip, kinds.unzip);
