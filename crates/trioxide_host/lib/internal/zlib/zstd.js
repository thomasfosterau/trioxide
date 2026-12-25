// Zstandard in node:zlib.

import { provide } from 'internal/optional';
import { Handle, ZlibBase, oneStep, readParameters } from 'internal/zlib/base';
import { constants } from 'internal/zlib/constants';
import { compressor, decompressor } from 'native:zstd';

const kindOf = (make, most) => ({
  flushes: constants.ZSTD_e_end,
  flush: constants.ZSTD_e_continue,
  finishFlush: constants.ZSTD_e_end,
  fullFlush: constants.ZSTD_e_flush,
  create(options) {
    const parameters = readParameters(options, most, 'ERR_ZSTD_INVALID_PARAM', 'zstd');
    const dictionary = ArrayBuffer.isView(options?.dictionary) ? options.dictionary : undefined;
    return { handle: new Handle(make(parameters, dictionary, options?.pledgedSrcSize ?? undefined)) };
  },
});
const compressing = kindOf(compressor, constants.ZSTD_c_overlapLog);
const decompressing = kindOf(decompressor, constants.ZSTD_d_windowLogMax);

class Zstd extends ZlibBase {
  constructor(options, kind) {
    super(options, kind, kind.create(options).handle);
  }
}

class ZstdCompress extends Zstd {
  constructor(options) {
    super(options, compressing);
  }
}

class ZstdDecompress extends Zstd {
  constructor(options) {
    super(options, decompressing);
  }
}

const [zstdCompress, zstdCompressSync] = oneStep(ZstdCompress, compressing);
const [zstdDecompress, zstdDecompressSync] = oneStep(ZstdDecompress, decompressing);
provide('zstd', {
  ZstdCompress,
  ZstdDecompress,
  zstdCompress,
  zstdCompressSync,
  zstdDecompress,
  zstdDecompressSync,
});
