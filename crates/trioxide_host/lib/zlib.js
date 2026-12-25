// node:zlib. Brotli and Zstandard are parts that programs have if they take one of their exports.

import { Buffer } from 'buffer';
import { invalidArgumentType, outOfRange } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { constants } from 'internal/zlib/constants';
import * as deflates from 'internal/zlib/deflate';
import { crc32 as nativeCrc32 } from 'native:deflate';

export { constants };
export const {
  Deflate, Inflate, Gzip, Gunzip, DeflateRaw, InflateRaw, Unzip,
  deflate, deflateSync, gzip, gzipSync, deflateRaw, deflateRawSync, unzip, unzipSync,
  inflate, inflateSync, gunzip, gunzipSync, inflateRaw, inflateRawSync,
} = deflates;

const missing = (part, name) =>
  function () {
    return required(part, `zlib.${name}`);
  };
export const {
  BrotliCompress, BrotliDecompress, brotliCompress, brotliCompressSync, brotliDecompress, brotliDecompressSync,
} = provided('brotli') ?? {
  BrotliCompress: missing('brotli', 'BrotliCompress'),
  BrotliDecompress: missing('brotli', 'BrotliDecompress'),
  brotliCompress: missing('brotli', 'brotliCompress'),
  brotliCompressSync: missing('brotli', 'brotliCompressSync'),
  brotliDecompress: missing('brotli', 'brotliDecompress'),
  brotliDecompressSync: missing('brotli', 'brotliDecompressSync'),
};
export const {
  ZstdCompress, ZstdDecompress, zstdCompress, zstdCompressSync, zstdDecompress, zstdDecompressSync,
} = provided('zstd') ?? {
  ZstdCompress: missing('zstd', 'ZstdCompress'),
  ZstdDecompress: missing('zstd', 'ZstdDecompress'),
  zstdCompress: missing('zstd', 'zstdCompress'),
  zstdCompressSync: missing('zstd', 'zstdCompressSync'),
  zstdDecompress: missing('zstd', 'zstdDecompress'),
  zstdDecompressSync: missing('zstd', 'zstdDecompressSync'),
};

const creator = (Class) => (options) => new Class(options);
export const createDeflate = creator(Deflate);
export const createInflate = creator(Inflate);
export const createDeflateRaw = creator(DeflateRaw);
export const createInflateRaw = creator(InflateRaw);
export const createGzip = creator(Gzip);
export const createGunzip = creator(Gunzip);
export const createUnzip = creator(Unzip);
export const createBrotliCompress = creator(BrotliCompress);
export const createBrotliDecompress = creator(BrotliDecompress);
export const createZstdCompress = creator(ZstdCompress);
export const createZstdDecompress = creator(ZstdDecompress);

export function crc32(data, value = 0) {
  if (typeof data !== 'string' && !ArrayBuffer.isView(data)) {
    throw invalidArgumentType(
      'data', 'of type string or an instance of Buffer, TypedArray, or DataView', data,
    );
  }
  if (typeof value !== 'number') throw invalidArgumentType('value', 'of type number', value);
  if (!Number.isInteger(value)) throw outOfRange('value', 'an integer', value);
  if (value < 0 || value > 0xffffffff) throw outOfRange('value', '>= 0 && <= 4294967295', value);
  return nativeCrc32(typeof data === 'string' ? Buffer.from(data) : data, value);
}

const names = [
  'Z_OK', 'Z_STREAM_END', 'Z_NEED_DICT', 'Z_ERRNO', 'Z_STREAM_ERROR', 'Z_DATA_ERROR', 'Z_MEM_ERROR',
  'Z_BUF_ERROR', 'Z_VERSION_ERROR',
];
export const codes = Object.freeze({
  ...Object.fromEntries(names.map((name) => [name, constants[name]])),
  ...Object.fromEntries(names.map((name) => [constants[name], name])),
});

const zlib = {
  crc32,
  Deflate,
  Inflate,
  Gzip,
  Gunzip,
  DeflateRaw,
  InflateRaw,
  Unzip,
  BrotliCompress,
  BrotliDecompress,
  ZstdCompress,
  ZstdDecompress,
  deflate,
  deflateSync,
  gzip,
  gzipSync,
  deflateRaw,
  deflateRawSync,
  unzip,
  unzipSync,
  inflate,
  inflateSync,
  gunzip,
  gunzipSync,
  inflateRaw,
  inflateRawSync,
  brotliCompress,
  brotliCompressSync,
  brotliDecompress,
  brotliDecompressSync,
  zstdCompress,
  zstdCompressSync,
  zstdDecompress,
  zstdDecompressSync,
  createDeflate,
  createInflate,
  createDeflateRaw,
  createInflateRaw,
  createGzip,
  createGunzip,
  createUnzip,
  createBrotliCompress,
  createBrotliDecompress,
  createZstdCompress,
  createZstdDecompress,
};
Object.defineProperties(zlib, {
  constants: { value: constants, enumerable: true },
  codes: { value: codes, enumerable: true },
});
// Old programs find the constants here too.
for (const [name, value] of Object.entries(constants)) {
  if (!name.startsWith('BROTLI')) Object.defineProperty(zlib, name, { value });
}
export default zlib;
