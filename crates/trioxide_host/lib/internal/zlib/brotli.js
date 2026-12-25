// Brotli in node:zlib.

import { provide } from 'internal/optional';
import { Handle, ZlibBase, inherit, oneStep, readParameters } from 'internal/zlib/base';
import { constants } from 'internal/zlib/constants';
import { Zlib } from 'internal/zlib/deflate';
import { compressor, decompressor } from 'native:brotli';

const kindOf = (make) => ({
  flushes: constants.BROTLI_OPERATION_EMIT_METADATA,
  flush: constants.BROTLI_OPERATION_PROCESS,
  finishFlush: constants.BROTLI_OPERATION_FINISH,
  fullFlush: constants.BROTLI_OPERATION_FLUSH,
  create: (options) => ({
    handle: new Handle(
      make(readParameters(options, constants.BROTLI_PARAM_NDIRECT, 'ERR_BROTLI_INVALID_PARAM', 'Brotli')),
    ),
  }),
});
const compressing = kindOf(compressor);
const decompressing = kindOf(decompressor);

function Brotli(options, kind) {
  ZlibBase.call(this, options, kind, kind.create(options).handle);
}
inherit(Brotli, Zlib);

function BrotliCompress(options) {
  if (!(this instanceof BrotliCompress)) return new BrotliCompress(options);
  Brotli.call(this, options, compressing);
}
inherit(BrotliCompress, Brotli);

function BrotliDecompress(options) {
  if (!(this instanceof BrotliDecompress)) return new BrotliDecompress(options);
  Brotli.call(this, options, decompressing);
}
inherit(BrotliDecompress, Brotli);

const [brotliCompress, brotliCompressSync] = oneStep(BrotliCompress, compressing);
const [brotliDecompress, brotliDecompressSync] = oneStep(BrotliDecompress, decompressing);
provide('brotli', {
  BrotliCompress,
  BrotliDecompress,
  brotliCompress,
  brotliCompressSync,
  brotliDecompress,
  brotliDecompressSync,
});
