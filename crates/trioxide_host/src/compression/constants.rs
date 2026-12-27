//! `zlib.constants`, in Node's order.

/// Names after a prefix, whose numbers start at one and go up by a step.
fn numbered(all: &mut Vec<(String, f64)>, prefix: &str, names: &str, start: i32, step: i32) {
    let mut number = start;
    for name in names.split_ascii_whitespace() {
        all.push((format!("{prefix}{name}"), number.into()));
        number += step;
    }
}

/// Pairs of a name and its number.
fn listed(all: &mut Vec<(String, f64)>, pairs: &[(&str, i32)]) {
    all.extend(
        pairs
            .iter()
            .map(|&(name, number)| (name.to_owned(), number.into())),
    );
}

pub(super) fn constants() -> Vec<(String, f64)> {
    let mut all = Vec::with_capacity(200);
    let own = &mut all;
    let names = "NO_FLUSH PARTIAL_FLUSH SYNC_FLUSH FULL_FLUSH FINISH BLOCK";
    numbered(own, "Z_", names, 0, 1);
    numbered(own, "Z_", "OK STREAM_END NEED_DICT", 0, 1);
    let names = "ERRNO STREAM_ERROR DATA_ERROR MEM_ERROR BUF_ERROR VERSION_ERROR";
    numbered(own, "Z_", names, -1, -1);
    listed(
        own,
        &[
            ("Z_NO_COMPRESSION", 0),
            ("Z_BEST_SPEED", 1),
            ("Z_BEST_COMPRESSION", 9),
            ("Z_DEFAULT_COMPRESSION", -1),
        ],
    );
    numbered(own, "Z_", "FILTERED HUFFMAN_ONLY RLE FIXED", 1, 1);
    listed(own, &[("Z_DEFAULT_STRATEGY", 0), ("ZLIB_VERNUM", 0x1400)]);
    let names =
        "DEFLATE INFLATE GZIP GUNZIP DEFLATERAW INFLATERAW UNZIP BROTLI_DECODE BROTLI_ENCODE";
    numbered(own, "", names, 1, 1);
    listed(
        own,
        &[
            ("ZSTD_DECOMPRESS", 11),
            ("ZSTD_COMPRESS", 10),
            ("Z_MIN_WINDOWBITS", 8),
            ("Z_MAX_WINDOWBITS", 15),
            ("Z_DEFAULT_WINDOWBITS", 15),
            ("Z_MIN_CHUNK", 64),
        ],
    );
    own.push(("Z_MAX_CHUNK".to_owned(), f64::INFINITY));
    listed(
        own,
        &[
            ("Z_DEFAULT_CHUNK", 16384),
            ("Z_MIN_MEMLEVEL", 1),
            ("Z_MAX_MEMLEVEL", 9),
            ("Z_DEFAULT_MEMLEVEL", 8),
            ("Z_MIN_LEVEL", -1),
            ("Z_MAX_LEVEL", 9),
            ("Z_DEFAULT_LEVEL", -1),
        ],
    );
    add_brotli(own);
    add_zstd(own);
    all
}

fn add_brotli(all: &mut Vec<(String, f64)>) {
    numbered(
        all,
        "BROTLI_OPERATION_",
        "PROCESS FLUSH FINISH EMIT_METADATA",
        0,
        1,
    );
    listed(all, &[("BROTLI_PARAM_MODE", 0)]);
    numbered(all, "BROTLI_MODE_", "GENERIC TEXT FONT", 0, 1);
    listed(
        all,
        &[
            ("BROTLI_DEFAULT_MODE", 0),
            ("BROTLI_PARAM_QUALITY", 1),
            ("BROTLI_MIN_QUALITY", 0),
            ("BROTLI_MAX_QUALITY", 11),
            ("BROTLI_DEFAULT_QUALITY", 11),
            ("BROTLI_PARAM_LGWIN", 2),
            ("BROTLI_MIN_WINDOW_BITS", 10),
            ("BROTLI_MAX_WINDOW_BITS", 24),
            ("BROTLI_LARGE_MAX_WINDOW_BITS", 30),
            ("BROTLI_DEFAULT_WINDOW", 22),
            ("BROTLI_PARAM_LGBLOCK", 3),
            ("BROTLI_MIN_INPUT_BLOCK_BITS", 16),
            ("BROTLI_MAX_INPUT_BLOCK_BITS", 24),
        ],
    );
    let names = "DISABLE_LITERAL_CONTEXT_MODELING SIZE_HINT LARGE_WINDOW NPOSTFIX NDIRECT";
    numbered(all, "BROTLI_PARAM_", names, 4, 1);
    let names = "ERROR SUCCESS NEEDS_MORE_INPUT NEEDS_MORE_OUTPUT";
    numbered(all, "BROTLI_DECODER_RESULT_", names, 0, 1);
    let names = "DISABLE_RING_BUFFER_REALLOCATION LARGE_WINDOW";
    numbered(all, "BROTLI_DECODER_PARAM_", names, 0, 1);
    let names = "NO_ERROR SUCCESS NEEDS_MORE_INPUT NEEDS_MORE_OUTPUT";
    numbered(all, "BROTLI_DECODER_", names, 0, 1);
    let names = "EXUBERANT_NIBBLE RESERVED EXUBERANT_META_NIBBLE SIMPLE_HUFFMAN_ALPHABET \
                 SIMPLE_HUFFMAN_SAME CL_SPACE HUFFMAN_SPACE CONTEXT_MAP_REPEAT BLOCK_LENGTH_1 \
                 BLOCK_LENGTH_2 TRANSFORM DICTIONARY WINDOW_BITS PADDING_1 PADDING_2 DISTANCE \
                 BLOCK_SWITCH";
    numbered(all, "BROTLI_DECODER_ERROR_FORMAT_", names, -1, -1);
    let names = "COMPOUND_DICTIONARY DICTIONARY_NOT_SET INVALID_ARGUMENTS ALLOC_CONTEXT_MODES \
                 ALLOC_TREE_GROUPS";
    numbered(all, "BROTLI_DECODER_ERROR_", names, -18, -1);
    let names = "CONTEXT_MAP RING_BUFFER_1 RING_BUFFER_2";
    numbered(all, "BROTLI_DECODER_ERROR_ALLOC_", names, -25, -1);
    listed(
        all,
        &[
            ("BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES", -30),
            ("BROTLI_DECODER_ERROR_UNREACHABLE", -31),
        ],
    );
}

fn add_zstd(all: &mut Vec<(String, f64)>) {
    numbered(all, "ZSTD_e_", "continue flush end", 0, 1);
    let names = "fast dfast greedy lazy lazy2 btlazy2 btopt btultra btultra2";
    numbered(all, "ZSTD_", names, 1, 1);
    let names =
        "compressionLevel windowLog hashLog chainLog searchLog minMatch targetLength strategy";
    numbered(all, "ZSTD_c_", names, 100, 1);
    let names = "enableLongDistanceMatching ldmHashLog ldmMinMatch ldmBucketSizeLog ldmHashRateLog";
    numbered(all, "ZSTD_c_", names, 160, 1);
    numbered(
        all,
        "ZSTD_c_",
        "contentSizeFlag checksumFlag dictIDFlag",
        200,
        1,
    );
    numbered(all, "ZSTD_c_", "nbWorkers jobSize overlapLog", 400, 1);
    listed(
        all,
        &[
            ("ZSTD_d_windowLogMax", 100),
            ("ZSTD_CLEVEL_DEFAULT", 3),
            ("ZSTD_error_no_error", 0),
            ("ZSTD_error_GENERIC", 1),
            ("ZSTD_error_prefix_unknown", 10),
            ("ZSTD_error_version_unsupported", 12),
            ("ZSTD_error_frameParameter_unsupported", 14),
            ("ZSTD_error_frameParameter_windowTooLarge", 16),
            ("ZSTD_error_corruption_detected", 20),
            ("ZSTD_error_checksum_wrong", 22),
            ("ZSTD_error_literals_headerWrong", 24),
            ("ZSTD_error_dictionary_corrupted", 30),
            ("ZSTD_error_dictionary_wrong", 32),
            ("ZSTD_error_dictionaryCreation_failed", 34),
            ("ZSTD_error_parameter_unsupported", 40),
            ("ZSTD_error_parameter_combination_unsupported", 41),
            ("ZSTD_error_parameter_outOfBound", 42),
            ("ZSTD_error_tableLog_tooLarge", 44),
            ("ZSTD_error_maxSymbolValue_tooLarge", 46),
            ("ZSTD_error_maxSymbolValue_tooSmall", 48),
            ("ZSTD_error_stabilityCondition_notRespected", 50),
            ("ZSTD_error_stage_wrong", 60),
            ("ZSTD_error_init_missing", 62),
            ("ZSTD_error_memory_allocation", 64),
            ("ZSTD_error_workSpace_tooSmall", 66),
            ("ZSTD_error_dstSize_tooSmall", 70),
            ("ZSTD_error_srcSize_wrong", 72),
            ("ZSTD_error_dstBuffer_null", 74),
            ("ZSTD_error_noForwardProgress_destFull", 80),
            ("ZSTD_error_noForwardProgress_inputEmpty", 82),
        ],
    );
}
