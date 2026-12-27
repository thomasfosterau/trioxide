//! Node's own modules: JavaScript in `trioxide_host/lib`, translated with the programs that
//! import them.
//!
//! As in Node many are written in the language itself, over a few functions in Rust. They import
//! those from `native:<module>`, which is a module of the `trioxide_host` crate; programs can't.
//! Others are all Rust: of those there is only a list of what they export here.

use std::{collections::BTreeSet, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::{node::NodeId, reference::ReferenceId};
use oxc_transformer::TransformOptions;
use rustc_hash::FxHashMap;
use trioxide_common::{Diagnostic, ModuleId};

use crate::{
    SourceModule, Target,
    environment::Missing,
    module::{DEFER, ExportEntry, Graph, ImportName, Parsed, parse},
};

macro_rules! sources {
    ($($name:literal $($typed:ident)? $(= $native:ident::$make:ident [$($export:ident)*])?),* $(,)?) => {
        &[$((
            $name,
            concat!("node:", $name),
            sources!(@file $name $($typed)? $($native::$make $($export)*)?),
        )),*]
    };
    // One that is all Rust. `make` returns its default export, whose members are the others.
    (@file $name:literal $native:ident::$make:ident $($export:ident)*) => {
        concat!(
            "import { ", stringify!($make), " as $make } from 'native:", stringify!($native), "';\n",
            "const $own = $make();\n",
            "export default $own;\n",
            "export const { ", $(stringify!($export), ", ",)* "} = $own;\n",
        )
    };
    (@file $name:literal) => {
        include_str!(concat!("../../trioxide_host/lib/", $name, ".js"))
    };
    (@file $name:literal ts) => {
        include_str!(concat!("../../trioxide_host/lib/", $name, ".ts"))
    };
}

/// Each module: its name, its specifier and its source.
const MODULES: &[Source] = sources![
    "assert" = assert::exports [
        Assert AssertionError CallTracker deepEqual deepStrictEqual doesNotMatch doesNotReject doesNotThrow equal fail ifError match
        notDeepEqual notDeepStrictEqual notEqual notStrictEqual ok partialDeepStrictEqual rejects
        strict strictEqual throws
    ],
    "assert/strict" = assert::strict [
        Assert AssertionError deepEqual deepStrictEqual doesNotMatch doesNotReject doesNotThrow equal fail ifError match
        notDeepEqual notDeepStrictEqual notEqual notStrictEqual ok partialDeepStrictEqual rejects
        strict strictEqual throws
    ],
    "async_hooks" = async_hooks::exports [
        AsyncLocalStorage AsyncResource asyncWrapProviders createHook executionAsyncId
        executionAsyncResource triggerAsyncId
    ],
    "buffer" = buffer::exports [
        Blob Buffer File INSPECT_MAX_BYTES SlowBuffer atob btoa constants isAscii isUtf8
        kMaxLength kStringMaxLength resolveObjectURL transcode
    ],
    "child_process" = child_process::exports [
        ChildProcess _forkChild exec execFile execFileSync execSync fork spawn spawnSync
    ],
    "cluster" = cluster::exports [
        SCHED_NONE SCHED_RR Worker disconnect fork isMaster isPrimary isWorker schedulingPolicy
        settings setupMaster setupPrimary worker workers
    ],
    "console" = console::exports [
        Console assert clear count countReset debug dir dirxml error group groupCollapsed groupEnd
        info log table time timeEnd timeLog trace warn
    ],
    "constants" = constants::exports [],
    "crypto" = crypto::exports [
        Cipheriv Decipheriv DiffieHellman DiffieHellmanGroup ECDH Hash Hmac KeyObject Sign Verify
        X509Certificate checkPrime checkPrimeSync constants createCipheriv createDecipheriv
        createDiffieHellman createDiffieHellmanGroup createECDH createHash createHmac
        createPrivateKey createPublicKey createSecretKey createSign createVerify diffieHellman
        generateKey generateKeyPair generateKeyPairSync generateKeySync generatePrime
        generatePrimeSync getCipherInfo getCiphers getCurves getDiffieHellman getFips getHashes
        getRandomValues hash hkdf hkdfSync pbkdf2 pbkdf2Sync privateDecrypt privateEncrypt
        publicDecrypt publicEncrypt randomBytes randomFill randomFillSync randomInt randomUUID
        scrypt scryptSync secureHeapUsed setEngine setFips sign subtle timingSafeEqual verify
        webcrypto
    ],
    "dgram" = dgram::exports [Socket createSocket],
    "diagnostics_channel" = diagnostics::exports [
        Channel channel hasSubscribers subscribe tracingChannel unsubscribe
    ],
    "dns" = dns::exports [
        ADDRCONFIG ADDRGETNETWORKPARAMS ALL BADFAMILY BADFLAGS BADHINTS BADNAME BADQUERY
        BADRESP BADSTR CANCELLED CONNREFUSED DESTRUCTION EOF FILE FORMERR LOADIPHLPAPI
        NODATA NOMEM NONAME NOTFOUND NOTIMP NOTINITIALIZED REFUSED Resolver SERVFAIL
        TIMEOUT V4MAPPED getDefaultResultOrder getServers lookup lookupService promises
        resolve resolve4 resolve6 resolveAny resolveCaa resolveCname resolveMx
        resolveNaptr resolveNs resolvePtr resolveSoa resolveSrv resolveTlsa resolveTxt
        reverse setDefaultResultOrder setServers
    ],
    "dns/promises" = dns::promises [
        ADDRGETNETWORKPARAMS BADFAMILY BADFLAGS BADHINTS BADNAME BADQUERY BADRESP BADSTR
        CANCELLED CONNREFUSED DESTRUCTION EOF FILE FORMERR LOADIPHLPAPI NODATA NOMEM
        NONAME NOTFOUND NOTIMP NOTINITIALIZED REFUSED Resolver SERVFAIL TIMEOUT
        getDefaultResultOrder getServers lookup lookupService resolve resolve4 resolve6
        resolveAny resolveCaa resolveCname resolveMx resolveNaptr resolveNs resolvePtr
        resolveSoa resolveSrv resolveTlsa resolveTxt reverse setDefaultResultOrder
        setServers
    ],
    "domain" = domain::exports [Domain _stack active create createDomain],
    "events" = events::exports [
        EventEmitter EventEmitterAsyncResource addAbortListener captureRejectionSymbol
        captureRejections defaultMaxListeners errorMonitor getEventListeners getMaxListeners init
        listenerCount on once setMaxListeners usingDomains
    ],
    "fs" = fs::exports [
        Dir Dirent F_OK FileReadStream FileWriteStream R_OK ReadStream Stats W_OK WriteStream X_OK _toUnixTimestamp access accessSync appendFile appendFileSync chmod chmodSync chown chownSync close closeSync constants copyFile copyFileSync cp cpSync createReadStream createWriteStream exists existsSync fchmod fchmodSync fchown fchownSync fdatasync fdatasyncSync fstat fstatSync fsync fsyncSync ftruncate ftruncateSync futimes futimesSync glob globSync lchown lchownSync link linkSync lstat lstatSync lutimes lutimesSync mkdir mkdirSync mkdtemp mkdtempSync open openAsBlob openSync opendir opendirSync promises read readFile readFileSync readSync readdir readdirSync readlink readlinkSync readv readvSync realpath realpathSync rename renameSync rm rmSync rmdir rmdirSync stat statSync statfs statfsSync symlink symlinkSync truncate truncateSync unlink unlinkSync unwatchFile utimes utimesSync watch watchFile write writeFile writeFileSync writeSync writev writevSync
    ],
    "fs/promises" = fs_promises::exports [
        access appendFile chmod chown constants copyFile cp glob lchmod lchown link lstat lutimes mkdir mkdtemp open opendir readFile readdir readlink realpath rename rm rmdir stat statfs symlink truncate unlink utimes watch writeFile
    ],
    "http" = http1::exports [
        Agent ClientRequest CloseEvent IncomingMessage METHODS MessageEvent OutgoingMessage
        STATUS_CODES Server ServerResponse WebSocket _connectionListener createServer get globalAgent maxHeaderSize
        request setMaxIdleHTTPParsers validateHeaderName validateHeaderValue
    ],
    "http2" = http2::exports [
        Http2ServerRequest Http2ServerResponse connect constants createSecureServer createServer
        getDefaultSettings getPackedSettings getUnpackedSettings performServerHandshake
        sensitiveHeaders
    ],
    "https" = https::exports [Agent Server createServer get globalAgent request],
    "inspector" = inspector::exports [
        Network NetworkResources Session close console open url waitForDebugger
    ],
    "inspector/promises" = inspector::promises [
        Network NetworkResources Session close console open url waitForDebugger
    ],
    "internal/async_hooks" = async_hooks::hooks [],
    "internal/blob" = blob::exports [Blob File blobOf createBlob],
    "internal/blocklist" = blocklist::exports [BlockList SocketAddress],
    "internal/broadcast" = broadcast::exports [BroadcastChannel],
    "internal/commonjs" = commonjs::exports [define enter evaluate link pick],
    "internal/crypto/asymmetric" = asymmetric::exports [
        ECDH Sign Verify createECDH createPrivateKey createPublicKey createSign createVerify
        diffieHellman generateKeyPair generateKeyPairSync privateDecrypt privateEncrypt
        publicDecrypt publicEncrypt sign verify
    ],
    "internal/crypto/common" = crypto::common_exports [
        Cipheriv Decipheriv Hash Hmac KeyObject createCipheriv createDecipheriv createHash
        createHmac createSecretKey generateKey generateKeySync getCipherInfo getCiphers getHashes
        getRandomValues hash hkdf hkdfSync pbkdf2 pbkdf2Sync randomBytes randomFill randomFillSync
        randomInt randomUUID scrypt scryptSync timingSafeEqual
    ],
    "internal/crypto/diffie_hellman" = exchange::exports [
        DiffieHellman DiffieHellmanGroup createDiffieHellman createDiffieHellmanGroup
    ],
    "internal/crypto/key" = crypto::key_exports [CryptoKey],
    "internal/crypto/primes" = primes::exports [
        checkPrime checkPrimeSync generatePrime generatePrimeSync
    ],
    "internal/crypto/streams" = crypto_streams::exports [],
    "internal/crypto/subtle" = web_crypto::exports [SubtleCrypto subtle],
    "internal/crypto/web" = crypto::globals [Crypto crypto],
    "internal/crypto/web_keys" = web_keys::exports [],
    "internal/crypto/x509" = certificate::exports [X509Certificate],
    "internal/errors" = errors::exports [
        AbortError SystemError checkArray checkBoolean checkFunction checkInteger checkNumber
        checkObject checkString codedError describeSystemError describedError fileError
        invalidArgumentType invalidArgumentValue outOfRange received systemError
    ],
    "internal/events/async_resource" = async_resource::exports [],
    "internal/fetch" = fetch::exports [],
    "internal/fetch/bridge" = fetch::bridge_exports [
        FormData Headers Request Response createHeaders createRequest createResponse headerPairs
        isFormData replaceHeaders requestState responseState setExtension takeBody
    ],
    "internal/fetch/fetch" = fetch_client::exports [],
    "internal/file_url" = file_url::exports [checkFileUrl isUrl pathOf],
    "internal/fs/blob" = fs_blob::exports [],
    "internal/fs/operations" = fs::operations [checkDescriptor checkOptions checkPath],
    "internal/fs/stats" = fs::stats [Dirent Stats constants],
    "internal/fs/streams" = fs_streams::exports [],
    "internal/fs/watch" = watch::exports [],
    "internal/handles" = handles::exports [NativeHandle],
    "internal/http/agent" = http1_client::agent_exports [Agent],
    "internal/http/client" = http1_client::exports [
        Agent ClientRequest agents get globalAgent request
    ],
    "internal/http2/client" = http2_client::exports [connect],
    "internal/http2/files" = http2_files::exports [respondWithFD respondWithFile],
    "internal/http2/secure" = http2_secure::exports [createSecureServer],
    "internal/ipc/handles" = ipc_handles::exports [],
    "internal/messaging" = messaging::exports [MessageChannel MessagePort setPortsWithin],
    "internal/navigator" = navigator::exports [],
    "internal/object_urls" = object_urls::exports [],
    "internal/optional" = optional::exports [builtInModules provide provided required],
    "internal/package_json" = package_json::exports [],
    "internal/performance" = performance::exports [
        Performance PerformanceEntry PerformanceMark PerformanceMeasure PerformanceObserver
        PerformanceObserverEntryList PerformanceResourceTiming performance
    ],
    "internal/performance/histogram" = histogram::exports [],
    "internal/process/channel" = ipc::process_channel [],
    "internal/process/credentials" = credentials::exports [],
    "internal/process/environment" = env_file::exports [],
    "internal/process/finalization" = finalization::exports [],
    "internal/process/input" = process_input::exports [],
    "internal/process/output" = process_output::exports [],
    "internal/process/system" = process_system::exports [],
    "internal/process/usage" = usage::exports [],
    "internal/process/warning" = warning::exports [emitWarning],
    "internal/source_map" = source_map::exports [],
    "internal/streams/adapters" = web_adapters::exports [],
    "internal/streams/common" ts,
    "internal/streams/duplexify" = duplexify::exports [],
    "internal/streams/readable" = web_streams::readable_exports [
        ReadableStream closeBytes createReadableBytes enqueue isDisturbed isLocked isReadableStream
        isStillReadable
    ],
    "internal/streams/transfer" = web_transfer::exports [],
    "internal/streams/transform" = web_streams::transform_exports [TransformStream],
    "internal/streams/writable" = web_streams::writable_exports [WritableStream],
    "internal/test/timers" = test_timers::exports [],
    "internal/tls/certificates",
    "internal/tls/client" = tls::client_exports [connect],
    "internal/tls/options" = tls::option_exports [held],
    "internal/tls/passphrase",
    "internal/tls/pfx",
    "internal/tls/roots",
    "internal/util/colors" = util::colors [hasColors palette],
    "internal/util/comparisons" = util::comparisons [
        isDeepEqual isDeepStrictEqual isPartialStrictEqual
    ],
    "internal/util/deprecate" = util::deprecates [deprecate],
    "internal/util/types" = util::types [types],
    "internal/websocket" = websocket::exports [],
    "internal/websocket/events" = web_events::exports [],
    "internal/worker/stdio" = worker_stdio::exports [],
    "internal/workers/bases",
    "internal/workers/bridge",
    "internal/workers/crypto",
    "internal/workers/entry",
    "internal/workers/fetch",
    "internal/workers/globals",
    "internal/workers/module",
    "internal/workers/process",
    "internal/x509" = x509::exports [canonicalIp fromPem isIssuedBy read toLegacy toPem],
    "module" = module::exports [
        Module SourceMap _cache _extensions _load _nodeModulePaths _resolveFilename _resolveLookupPaths builtinModules constants createRequire enableCompileCache findPackageJSON findSourceMap flushCompileCache getCompileCacheDir getSourceMapsSupport globalPaths isBuiltin wrap wrapper
    ],
    "net" = net::exports [
        BlockList Server Socket SocketAddress Stream connect createConnection createServer
        getDefaultAutoSelectFamily getDefaultAutoSelectFamilyAttemptTimeout isIP isIPv4 isIPv6
        setDefaultAutoSelectFamily setDefaultAutoSelectFamilyAttemptTimeout
    ],
    "os" = os::exports [
        EOL arch availableParallelism constants cpus devNull endianness freemem getPriority homedir
        hostname loadavg machine networkInterfaces platform release setPriority tmpdir totalmem
        type userInfo uptime version
    ],
    "path" = path::exports [
        _makeLong basename delimiter dirname extname format isAbsolute join matchesGlob
        normalize parse posix relative resolve sep toNamespacedPath win32
    ],
    "path/posix" = path::posix [
        _makeLong basename delimiter dirname extname format isAbsolute join matchesGlob
        normalize parse posix relative resolve sep toNamespacedPath win32
    ],
    "path/win32" = path::win32 [
        _makeLong basename delimiter dirname extname format isAbsolute join matchesGlob
        normalize parse posix relative resolve sep toNamespacedPath win32
    ],
    "perf_hooks" = histogram::perf_hooks [
        Performance PerformanceEntry PerformanceMark PerformanceMeasure PerformanceObserver
        PerformanceObserverEntryList PerformanceResourceTiming constants createHistogram
        monitorEventLoopDelay performance
    ],
    "process" = process::exports [
        abort allowedNodeEnvironmentFlags arch argv argv0 assert availableMemory chdir
        config constrainedMemory cpuUsage cwd debugPort domain emitWarning env execArgv
        execPath execve exit features finalization getBuiltinModule getegid geteuid getgid
        getgroups getuid hasUncaughtExceptionCaptureCallback hrtime initgroups kill
        loadEnvFile memoryUsage nextTick openStdin pid platform ppid ref release
        resourceUsage setSourceMapsEnabled setUncaughtExceptionCaptureCallback setegid
        seteuid setgid setgroups setuid sourceMapsEnabled stderr stdin stdout threadCpuUsage
        title umask unref uptime version versions
    ],
    "punycode" = punycode::exports [decode encode toASCII toUnicode ucs2 version],
    "querystring" = querystring::exports [
        decode encode escape parse stringify unescape unescapeBuffer
    ],
    "readline" = readline::exports [
        Interface clearLine clearScreenDown createInterface cursorTo emitKeypressEvents moveCursor
        promises
    ],
    "readline/promises" = readline::promises [Interface Readline createInterface],
    "sea" = sea::exports [getAsset getAssetAsBlob getAssetKeys getRawAsset isSea],
    "sqlite" = sqlite::exports [DatabaseSync StatementSync backup constants],
    "stream" = streams::exports [
        Duplex PassThrough Readable Stream Transform Writable _isArrayBufferView _isUint8Array
        _uint8ArrayToBuffer addAbortSignal compose destroy duplexPair finished
        getDefaultHighWaterMark isDestroyed isDisturbed isErrored isReadable isWritable pipeline
        promises setDefaultHighWaterMark
    ],
    "stream/consumers" = stream_consumers::exports [arrayBuffer blob buffer json text],
    "stream/promises" = streams::promises_exports [finished pipeline],
    "stream/web" = web_classes::exports [
        ByteLengthQueuingStrategy CompressionStream CountQueuingStrategy DecompressionStream
        ReadableByteStreamController ReadableStream ReadableStreamBYOBReader
        ReadableStreamBYOBRequest ReadableStreamDefaultController ReadableStreamDefaultReader
        TextDecoderStream TextEncoderStream TransformStream TransformStreamDefaultController
        WritableStream WritableStreamDefaultController WritableStreamDefaultWriter
    ],
    "string_decoder" = string_decoder::exports [StringDecoder],
    "sys" = util::exports [
        MIMEParams MIMEType TextDecoder TextEncoder _extend aborted callbackify debug debuglog
        deprecate diff format formatWithOptions getSystemErrorMap getSystemErrorMessage
        getSystemErrorName inherits inspect isArray isBoolean isBuffer isDate isDeepStrictEqual
        isError isFunction isNull isNullOrUndefined isNumber isObject isPrimitive isRegExp
        isString isSymbol isUndefined log parseArgs parseEnv promisify setTraceSigInt
        stripVTControlCharacters styleText toUSVString types
    ],
    "test" = test_runner::exports [
        after afterEach assert before beforeEach describe it mock only run skip snapshot suite test
        todo
    ],
    "test/reporters" = test_reporters::exports [dot junit lcov spec tap],
    "timers" = timers::exports [
        clearImmediate clearInterval clearTimeout promises setImmediate setInterval setTimeout
    ],
    "timers/promises" = timers::promises [scheduler setImmediate setInterval setTimeout],
    "tls" = tls::exports [
        CLIENT_RENEG_LIMIT CLIENT_RENEG_WINDOW DEFAULT_CIPHERS DEFAULT_ECDH_CURVE
        DEFAULT_MAX_VERSION DEFAULT_MIN_VERSION SecureContext Server TLSSocket checkServerIdentity
        connect convertALPNProtocols createSecureContext createServer getCACertificates getCiphers
        rootCertificates setDefaultCACertificates
    ],
    "trace_events" = trace_events::exports [createTracing getEnabledCategories],
    "tty" = terminal::exports [ReadStream WriteStream isatty],
    "url" = url::exports [
        URL URLSearchParams Url domainToASCII domainToUnicode fileURLToPath fileURLToPathBuffer
        format parse pathToFileURL resolve resolveObject urlToHttpOptions
    ],
    "util" = util::exports [
        MIMEParams MIMEType TextDecoder TextEncoder _extend aborted callbackify debug debuglog
        deprecate diff format formatWithOptions getSystemErrorMap getSystemErrorMessage
        getSystemErrorName inherits inspect isArray isBoolean isBuffer isDate isDeepStrictEqual
        isError isFunction isNull isNullOrUndefined isNumber isObject isPrimitive isRegExp
        isString isSymbol isUndefined log parseArgs parseEnv promisify setTraceSigInt
        stripVTControlCharacters styleText toUSVString types
    ],
    "util/types" = util::all_types [
        isAnyArrayBuffer isArgumentsObject isArrayBuffer isArrayBufferView isAsyncFunction
        isBigInt64Array isBigIntObject isBigUint64Array isBooleanObject isBoxedPrimitive
        isCryptoKey isDataView isDate isExternal isFloat16Array isFloat32Array isFloat64Array
        isGeneratorFunction isGeneratorObject isInt16Array isInt32Array isInt8Array isKeyObject
        isMap isMapIterator isModuleNamespaceObject isNativeError isNumberObject isPromise
        isProxy isRegExp isSet isSetIterator isSharedArrayBuffer isStringObject isSymbolObject
        isTypedArray isUint16Array isUint32Array isUint8Array isUint8ClampedArray isWeakMap
        isWeakSet
    ],
    "v8" = v8::exports [
        DefaultDeserializer DefaultSerializer Deserializer GCProfiler Serializer
        cachedDataVersionTag deserialize getCppHeapStatistics getHeapCodeStatistics
        getHeapSpaceStatistics getHeapStatistics isStringOneByteRepresentation serialize
        setFlagsFromString setHeapSnapshotNearHeapLimit startupSnapshot stopCoverage takeCoverage
    ],
    "worker_threads" = worker_threads::exports [
        BroadcastChannel MessageChannel MessagePort SHARE_ENV Worker getEnvironmentData
        isInternalThread isMainThread isMarkedAsUntransferable markAsUncloneable
        markAsUntransferable moveMessagePortToContext parentPort postMessageToThread
        receiveMessageOnPort resourceLimits setEnvironmentData threadId threadName workerData
    ],
    "internal/zlib/brotli" = brotli::exports [],
    "internal/zlib/zstd" = zstd::exports [],
    "zlib" = compression::exports [
        BrotliCompress BrotliDecompress Deflate DeflateRaw Gunzip Gzip Inflate InflateRaw Unzip
        ZstdCompress ZstdDecompress brotliCompress brotliCompressSync brotliDecompress
        brotliDecompressSync codes constants crc32 createBrotliCompress createBrotliDecompress
        createDeflate createDeflateRaw createGunzip createGzip createInflate createInflateRaw
        createUnzip createZstdCompress createZstdDecompress deflate deflateRaw deflateRawSync
        deflateSync gunzip gunzipSync gzip gzipSync inflate inflateRaw inflateRawSync inflateSync
        unzip unzipSync zstdCompress zstdCompressSync zstdDecompress zstdDecompressSync
    ],
];

/// The modules that programs only get with `node:`, as packages may have their names.
const PREFIXED: &[&str] = &["sea", "sqlite", "test", "test/reporters"];

/// The module that sets up a worker before its own does.
pub const WORKER_PRELUDE: &str = "node:worker_threads";

/// The module that each process of the program has before its own, if there may be several.
pub const CLUSTER: &str = "node:cluster";

/// The module that `node:buffer` has too, but only if the program asks it for these.
const BLOB: &str = "global:internal/blob";
/// The module of the globals of Web Crypto.
const WEB_CRYPTO: &str = "global:internal/crypto/web";
/// The module of `performance` and its classes. The runtime itself has one with only `now`.
const PERFORMANCE: &str = "global:internal/performance";
const BLOB_NAMES: &[&str] = &["Blob", "File"];

/// Modules that are Rust, and so import nothing, but need another one to be there.
const NEEDED: &[(&str, &str)] = &[
    // All of it, not only what the runtime has from the start.
    ("cluster", "process"),
    ("domain", "process"),
    ("internal/broadcast", "internal/websocket/events"),
    ("internal/fetch", "internal/blob"),
    ("internal/fetch/bridge", "internal/blob"),
    ("internal/fetch/fetch", "internal/blob"),
    ("internal/messaging", "internal/websocket/events"),
    ("internal/websocket", "internal/blob"),
    ("internal/websocket", "internal/websocket/events"),
    ("test", "internal/fs/streams"),
    ("test", "process"),
    ("test/reporters", "process"),
    ("worker_threads", "internal/websocket/events"),
    ("worker_threads", "process"),
];

/// The modules whose sockets processes can send each other.
const PASSED: &[&str] = &["cluster", "dgram", "http", "http2", "https", "net", "tls"];

/// Modules that another one only needs if the program names something of theirs anywhere, since
/// they take long to compile. What isn't there says so when it's called.
const OPTIONAL: &[(&str, &str, &[&str])] = &[
    (
        "async_hooks",
        "internal/async_hooks",
        &[
            "createHook",
            "executionAsyncId",
            "executionAsyncResource",
            "triggerAsyncId",
        ],
    ),
    ("buffer", "internal/object_urls", &["resolveObjectURL"]),
    ("crypto", "internal/crypto/streams", TRANSFORMS),
    ("crypto", "internal/crypto/asymmetric", ASYMMETRIC),
    ("crypto", "internal/crypto/x509", &["X509Certificate"]),
    ("crypto", "internal/crypto/diffie_hellman", DIFFIE_HELLMAN),
    (
        "crypto",
        "internal/crypto/primes",
        &[
            "checkPrime",
            "checkPrimeSync",
            "generatePrime",
            "generatePrimeSync",
        ],
    ),
    (
        "crypto",
        "internal/crypto/subtle",
        &["subtle", "toCryptoKey"],
    ),
    ("internal/crypto/web", "internal/crypto/subtle", &["subtle"]),
    (
        "internal/crypto/subtle",
        "internal/crypto/web_keys",
        ASYMMETRIC_NAMES,
    ),
    (
        "events",
        "internal/events/async_resource",
        &["EventEmitterAsyncResource"],
    ),
    ("fs", "fs/promises", &["promises"]),
    ("fs", "internal/fs/blob", &["openAsBlob"]),
    ("fs", "internal/fs/streams", STREAMS),
    (
        "fs",
        "internal/fs/watch",
        &["unwatchFile", "watch", "watchFile"],
    ),
    ("fs/promises", "internal/fs/streams", STREAMS),
    ("fs/promises", "internal/fs/watch", &["watch"]),
    ("fs/promises", "stream/web", &["readableWebStream"]),
    ("module", "internal/package_json", &["findPackageJSON"]),
    ("module", "internal/source_map", &["SourceMap"]),
    ("test", "internal/test/timers", &["timers"]),
    (
        "internal/tls/certificates",
        "internal/crypto/x509",
        &["getPeerX509Certificate", "getX509Certificate"],
    ),
    ("https", "internal/tls/certificates", CERTIFICATES),
    ("https", "internal/tls/passphrase", &["passphrase"]),
    ("https", "internal/tls/pfx", &["pfx"]),
    (
        "internal/http2/client",
        "internal/tls/certificates",
        CERTIFICATES,
    ),
    (
        "internal/http2/client",
        "internal/tls/passphrase",
        &["passphrase"],
    ),
    ("internal/http2/client", "internal/tls/pfx", &["pfx"]),
    (
        "internal/tls/client",
        "internal/tls/certificates",
        CERTIFICATES,
    ),
    (
        "internal/tls/client",
        "internal/tls/passphrase",
        &["passphrase"],
    ),
    ("internal/tls/client", "internal/tls/pfx", &["pfx"]),
    (
        "internal/http2/secure",
        "internal/tls/certificates",
        CERTIFICATES,
    ),
    (
        "internal/http2/secure",
        "internal/tls/passphrase",
        &["passphrase"],
    ),
    ("internal/http2/secure", "internal/tls/pfx", &["pfx"]),
    ("tls", "internal/tls/certificates", CERTIFICATES),
    ("tls", "internal/tls/passphrase", &["passphrase"]),
    ("tls", "internal/tls/pfx", &["pfx"]),
    (
        "http2",
        "internal/http2/files",
        &["respondWithFD", "respondWithFile"],
    ),
    ("cluster", "dgram", &["dgram"]),
    // A process may get sockets in a message whatever it names itself.
    ("child_process", "internal/ipc/handles", PASSED),
    ("cluster", "internal/ipc/handles", PASSED),
    ("internal/process/channel", "internal/ipc/handles", PASSED),
    ("internal/ipc/handles", "dgram", &["dgram"]),
    ("net", "internal/blocklist", &["BlockList", "SocketAddress"]),
    // What another program sends this one, or hears from it.
    (
        "process",
        "internal/process/channel",
        &["'message'", "\"message\"", "cluster", "disconnect", "send"],
    ),
    ("process", "internal/process/credentials", CREDENTIALS),
    ("process", "internal/process/environment", &["loadEnvFile"]),
    (
        "process",
        "internal/process/finalization",
        &["finalization"],
    ),
    ("process", "internal/process/input", &["openStdin", "stdin"]),
    // The reports of tests go to them.
    (
        "process",
        "internal/process/output",
        &["'node:test'", "\"node:test\"", "stderr", "stdout"],
    ),
    (
        "process",
        "internal/process/usage",
        &[
            "availableMemory",
            "constrainedMemory",
            "cpuUsage",
            "memoryUsage",
            "resourceUsage",
            "threadCpuUsage",
        ],
    ),
    (
        "tls",
        "internal/tls/roots",
        &["getCACertificates", "rootCertificates"],
    ),
    (
        "internal/streams/readable",
        "internal/streams/transfer",
        TRANSFERS,
    ),
    ("stream/web", "internal/streams/transfer", TRANSFERS),
    (
        "internal/streams/transfer",
        "global:internal/messaging",
        MOVED_STREAMS,
    ),
    ("stream", "internal/streams/adapters", WEB_PIPES),
    (
        "stream/consumers",
        "global:internal/blob",
        &["Blob", "blob"],
    ),
    (
        "stream",
        "internal/streams/duplexify",
        &["Duplex", "compose"],
    ),
    // A worker needs the classes of the objects it's sent, whatever it names itself.
    (
        "url",
        "internal/object_urls",
        &["createObjectURL", "resolveObjectURL"],
    ),
    ("worker_threads", "global:internal/blob", BLOB_NAMES),
    ("worker_threads", "internal/crypto/asymmetric", ASYMMETRIC),
    ("worker_threads", "internal/crypto/key", &["subtle"]),
    (
        "worker_threads",
        "internal/crypto/common",
        &["createSecretKey", "generateKey", "generateKeySync"],
    ),
    (
        "worker_threads",
        "internal/performance/histogram",
        &["createHistogram", "monitorEventLoopDelay"],
    ),
    ("worker_threads", "internal/streams/transfer", WEB_STREAMS),
    (
        "worker_threads",
        "internal/worker/stdio",
        &["stderr", "stdout"],
    ),
];
const CREDENTIALS: &[&str] = &[
    "execve",
    "getegid",
    "geteuid",
    "getgid",
    "getgroups",
    "getuid",
    "initgroups",
    "setegid",
    "seteuid",
    "setgid",
    "setgroups",
    "setuid",
    "umask",
];
/// Like [`OPTIONAL`], but for names too common to look for anywhere: the program has to take one
/// of these exports from the module.
const OPTIONAL_EXPORTS: &[(&str, &str, &[&str])] = &[
    (
        "http",
        "internal/http/client",
        &["Agent", "ClientRequest", "get", "globalAgent", "request"],
    ),
    (
        "http",
        "internal/websocket",
        &["CloseEvent", "MessageEvent", "WebSocket"],
    ),
    ("http2", "internal/http2/client", &["connect"]),
    ("http2", "internal/http2/secure", &["createSecureServer"]),
    (
        "zlib",
        "internal/zlib/brotli",
        &[
            "BrotliCompress",
            "BrotliDecompress",
            "brotliCompress",
            "brotliCompressSync",
            "brotliDecompress",
            "brotliDecompressSync",
            "createBrotliCompress",
            "createBrotliDecompress",
        ],
    ),
    (
        "zlib",
        "internal/zlib/zstd",
        &[
            "ZstdCompress",
            "ZstdDecompress",
            "zstdCompress",
            "zstdCompressSync",
            "zstdDecompress",
            "zstdDecompressSync",
            "createZstdCompress",
            "createZstdDecompress",
        ],
    ),
];

/// What the modules in Rust assign that may be properties of a program's objects: the states of
/// streams of other libraries, errors and sockets.
pub(crate) const ASSIGNED: &[&str] = &[
    "_httpMessage",
    "code",
    "errorEmitted",
    "errored",
    "host",
    "hostname",
    "message",
    "port",
    "server",
];
/// What tells more of the certificates of a TLS connection.
const CERTIFICATES: &[&str] = &[
    "checkServerIdentity",
    "getCertificate",
    "getPeerCertificate",
    "getPeerX509Certificate",
    "getX509Certificate",
];
/// What `node:crypto` does with asymmetric keys.
const ASYMMETRIC: &[&str] = &[
    "ECDH",
    "Sign",
    "Verify",
    "createECDH",
    "createPrivateKey",
    "createPublicKey",
    "createSign",
    "createVerify",
    "diffieHellman",
    "generateKeyPair",
    "generateKeyPairSync",
    "privateDecrypt",
    "privateEncrypt",
    "publicDecrypt",
    "publicEncrypt",
    "sign",
    "verify",
];
/// What `node:crypto` has for the Diffie-Hellman key exchange modulo a prime.
const DIFFIE_HELLMAN: &[&str] = &[
    "DiffieHellman",
    "DiffieHellmanGroup",
    "createDiffieHellman",
    "createDiffieHellmanGroup",
    // The type of key.
    "dh",
    "getDiffieHellman",
];
/// A word in the name of each asymmetric algorithm of Web Crypto.
const ASYMMETRIC_NAMES: &[&str] = &[
    "ECDH", "ECDSA", "Ed25519", "Ed448", "RSA", "RSASSA", "X25519", "X448",
];
/// What transfers something.
const TRANSFERS: &[&str] = &["postMessage", "transfer", "transferList"];
/// All that brings `internal/streams/transfer`.
const MOVED_STREAMS: &[&str] = &[
    "ReadableStream",
    "TransformStream",
    "WritableStream",
    "postMessage",
    "transfer",
    "transferList",
];
/// What programs name that have both Node's streams and web streams.
const WEB_PIPES: &[&str] = &[
    "CompressionStream",
    "DecompressionStream",
    "ReadableStream",
    "TextDecoderStream",
    "TextEncoderStream",
    "TransformStream",
    "WritableStream",
    "fromWeb",
    "toWeb",
];
const WEB_STREAMS: &[&str] = &["ReadableStream", "TransformStream", "WritableStream"];
/// What uses a hash or a cipher as a stream.
const TRANSFORMS: &[&str] = &["end", "pipe", "pipeThrough", "pipeline", "stream"];
const STREAMS: &[&str] = &[
    "FileReadStream",
    "FileWriteStream",
    "ReadStream",
    "WriteStream",
    "createReadStream",
    "createWriteStream",
    "readLines",
];

/// The globals that a module of Node's defines, once something imports it. `global:` stands for
/// a module that programs can't import.
pub const GLOBALS: &[(&str, &str)] = &[
    ("Blob", BLOB),
    ("BroadcastChannel", "global:internal/broadcast"),
    ("Buffer", "node:buffer"),
    ("ByteLengthQueuingStrategy", "node:stream/web"),
    ("CompressionStream", "node:stream/web"),
    ("CountQueuingStrategy", "node:stream/web"),
    ("Crypto", WEB_CRYPTO),
    ("CryptoKey", WEB_CRYPTO),
    ("DecompressionStream", "node:stream/web"),
    ("File", BLOB),
    ("FormData", "global:internal/fetch"),
    ("Headers", "global:internal/fetch"),
    ("MessageChannel", "global:internal/messaging"),
    ("MessageEvent", "global:internal/websocket/events"),
    ("MessagePort", "global:internal/messaging"),
    ("Navigator", "global:internal/navigator"),
    ("Performance", PERFORMANCE),
    ("PerformanceEntry", PERFORMANCE),
    ("PerformanceMark", PERFORMANCE),
    ("PerformanceMeasure", PERFORMANCE),
    ("PerformanceObserver", PERFORMANCE),
    ("PerformanceObserverEntryList", PERFORMANCE),
    ("PerformanceResourceTiming", PERFORMANCE),
    ("ReadableByteStreamController", "node:stream/web"),
    ("ReadableStream", "node:stream/web"),
    ("ReadableStreamBYOBReader", "node:stream/web"),
    ("ReadableStreamBYOBRequest", "node:stream/web"),
    ("ReadableStreamDefaultController", "node:stream/web"),
    ("ReadableStreamDefaultReader", "node:stream/web"),
    ("Request", "global:internal/fetch"),
    ("Response", "global:internal/fetch"),
    ("SubtleCrypto", WEB_CRYPTO),
    ("TextDecoderStream", "node:stream/web"),
    ("TextEncoderStream", "node:stream/web"),
    ("TransformStream", "node:stream/web"),
    ("TransformStreamDefaultController", "node:stream/web"),
    ("URL", "node:url"),
    ("URLSearchParams", "node:url"),
    ("WebSocket", "global:internal/websocket"),
    ("WritableStream", "node:stream/web"),
    ("WritableStreamDefaultController", "node:stream/web"),
    ("WritableStreamDefaultWriter", "node:stream/web"),
    ("console", "node:console"),
    ("crypto", WEB_CRYPTO),
    ("fetch", "global:internal/fetch/fetch"),
    ("navigator", "global:internal/navigator"),
    ("performance", PERFORMANCE),
    ("process", "node:process"),
];

/// The members of globals that the runtime has without the module.
const OWN_MEMBERS: &[(&str, &[&str])] = &[("performance", &["now"]), ("process", PROCESS)];
const PROCESS: &[&str] = &[
    "argv", "cwd", "env", "exit", "exitCode", "hrtime", "nextTick", "pid", "platform", "stderr",
    "stdout", "uptime",
];

/// Which of Node's modules are in the program.
#[derive(Debug)]
pub struct Library<'m> {
    ids: FxHashMap<&'static str, ModuleId>,
    missing: &'m Missing,
    target: Target,
}

impl Library<'_> {
    /// The module a specifier stands for, in the library itself or in the program.
    pub fn get(&self, specifier: &str, is_library: bool) -> Option<ModuleId> {
        let (name, ..) = self.find(specifier, is_library)?;
        self.ids.get(name).copied()
    }

    /// What a specifier stands for where it is written: a module the environment lacks only
    /// exists for the library.
    fn find(&self, specifier: &str, is_library: bool) -> Option<&'static Source> {
        let specifier = self.target.module(specifier).unwrap_or(specifier);
        find(specifier, is_library).filter(|(name, ..)| {
            is_library || specifier.starts_with("global:") || !self.missing.has_module(name)
        })
    }

    /// Whether the environment lacks the module of Node's that a program imports.
    pub fn is_missing(&self, specifier: &str) -> bool {
        public_name(specifier).is_some_and(|name| self.missing.has_module(name))
    }

    /// The error for an import of a module the environment lacks.
    pub fn missing_message(&self, specifier: &str) -> String {
        self.missing.import_message(specifier)
    }

    /// The specifiers programs can import, for messages.
    pub fn list(&self) -> String {
        list(self.missing)
    }

    /// Makes a module that uses a global of the library import what defines it, before the
    /// rest.
    fn request_globals(&self, module: &mut Parsed<'_>) {
        let unresolved = module.scoping.root_unresolved_references();
        let own = self.target.globals();
        let others = GLOBALS
            .iter()
            .filter(|(global, _)| !own.iter().any(|(name, _)| name == global));
        for (global, specifier) in own.iter().chain(others) {
            if !module.is_library && self.missing.has_global(global) {
                continue;
            }
            // The runtime has all of `console` but the class.
            if *global == "console" && !mentions(module.module.source, &["Console"]) {
                continue;
            }
            let own = OWN_MEMBERS.iter().find(|(name, _)| name == global);
            let is_used = unresolved.iter().any(|(name, references)| {
                *name == **global
                    && own.is_none_or(|(_, members)| {
                        let mut references = references.iter();
                        references.any(|&reference| !takes_only(module, reference, members))
                    })
            });
            let is_itself = module.module.path == Path::new(specifier)
                || specifier.strip_prefix("global:").is_some_and(|name| {
                    module
                        .module
                        .path
                        .to_str()
                        .is_some_and(|path| path.ends_with(name))
                });
            // The environment may have the global but not the module.
            let specifier = if !module.is_library && self.is_missing(specifier) {
                specifier.replacen("node:", "global:", 1)
            } else {
                (*specifier).to_owned()
            };
            if is_used && !is_itself && !module.specifiers.contains(&specifier) {
                module.specifiers.insert(0, specifier);
            }
        }
    }

    fn requested(&self, module: &Parsed<'_>) -> Vec<&'static Source> {
        module
            .specifiers
            .iter()
            .chain(&module.dynamic)
            .map(|specifier| specifier.strip_prefix(DEFER).unwrap_or(specifier))
            .filter_map(|specifier| self.find(specifier, module.is_library))
            .collect()
    }
}

/// Whether a reference to a global is only for one of these members, or for its type.
fn takes_only(module: &Parsed<'_>, reference: ReferenceId, members: &[&str]) -> bool {
    let node = module.scoping.get_reference(reference).node_id();
    match module.nodes.parent_kind(node) {
        AstKind::StaticMemberExpression(member) => {
            let name = &*member.property.name;
            let is_stream = matches!(name, "stderr" | "stdout") && !module.is_library;
            members.contains(&name) && (!is_stream || is_only_written(module, member.node_id()))
        }
        AstKind::UnaryExpression(unary) => unary.operator.is_typeof(),
        _ => false,
    }
}

/// Whether a program does no more with `process.stdout` than write to it, or ask if it's a terminal.
fn is_only_written(module: &Parsed<'_>, stream: NodeId) -> bool {
    let AstKind::StaticMemberExpression(member) = module.nodes.parent_kind(stream) else {
        return false;
    };
    match &*member.property.name {
        "fd" | "isTTY" => true,
        "write" => matches!(
            module.nodes.parent_kind(member.node_id()),
            AstKind::CallExpression(call)
                if call.callee.span() == member.span
                    && matches!(&call.arguments[..], [only] if !only.is_spread())
        ),
        _ => false,
    }
}

/// Comes before a specifier that a `CommonJS` file requires. Of a module of Node's, that only fails when
/// it runs. An `import()` of an ES module gives its namespace object at once.
pub const REQUIRE: &str = "require:";

type Source = (&'static str, &'static str, &'static str);

fn find(specifier: &str, is_library: bool) -> Option<&'static Source> {
    let specifier = specifier.strip_prefix(REQUIRE).unwrap_or(specifier);
    let global = specifier.strip_prefix("global:");
    let node = specifier.strip_prefix("node:");
    let name = global.or(node).unwrap_or(specifier);
    if !is_library && global.or(node).is_none() && PREFIXED.contains(&name) {
        return None;
    }
    MODULES
        .iter()
        .find(|(own, ..)| *own == name && (is_library || global.is_some() || !is_internal(own)))
}

fn is_internal(name: &str) -> bool {
    name.starts_with("internal/")
}

/// Whether a module of the library is one that programs can't import.
pub fn is_internal_path(path: &Path) -> bool {
    path.starts_with("node:internal")
}

/// The module of `trioxide_host` a specifier in the library stands for.
pub fn native(specifier: &str) -> Option<&str> {
    specifier.strip_prefix("native:")
}

/// The names of the modules programs can import, without `node:`.
pub fn public_names() -> impl Iterator<Item = &'static str> {
    MODULES
        .iter()
        .map(|(name, ..)| *name)
        .filter(|name| !is_internal(name))
}

/// The name of the module of Node's that a program means by `specifier`.
pub fn public_name(specifier: &str) -> Option<&'static str> {
    if specifier.starts_with("global:") {
        return None;
    }
    find(specifier, false).map(|(name, ..)| *name)
}

/// The specifiers programs can import, for messages.
pub fn list(missing: &Missing) -> String {
    let public: Vec<&str> = MODULES
        .iter()
        .filter(|(name, ..)| !is_internal(name) && !missing.has_module(name))
        .map(|(_, specifier, _)| *specifier)
        .collect();
    public.join(", ")
}

/// The modules of `trioxide_host` that the program calls.
pub fn natives(graph: &Graph<'_>) -> Vec<String> {
    let used: BTreeSet<&str> = graph
        .0
        .iter()
        .filter(|module| module.is_library)
        .flat_map(|module| {
            let imports = module.imports.values().map(|(specifier, _)| specifier);
            // The target may have a module of the library instead.
            imports.filter(|specifier| !module.requests.contains_key(*specifier))
        })
        .filter_map(|specifier| native(specifier))
        .collect();
    used.into_iter().map(str::to_owned).collect()
}

/// Parses the modules of Node's that the program needs and adds them to `parsed`.
pub fn add<'a, 'm>(
    allocator: &'a Allocator,
    options: &TransformOptions,
    has_workers: bool,
    parsed: &mut FxHashMap<ModuleId, Parsed<'a>>,
    missing: &'m Missing,
    target: Target,
    diagnostics: &mut Vec<Diagnostic>,
) -> Library<'m> {
    let mut library = Library {
        ids: FxHashMap::default(),
        missing,
        target,
    };
    let mut wanted = Vec::new();
    let mut next = 0;
    let has_blobs = parsed.values().any(imports_blobs);
    let mentioned = OPTIONAL.iter().filter(|(.., names)| {
        let mut sources = parsed.values().map(|module| module.module.source);
        sources.any(|source| mentions(source, names))
    });
    let taken = OPTIONAL_EXPORTS
        .iter()
        .filter(|(name, _, exports)| parsed.values().any(|module| takes(module, name, exports)));
    let optional = mentioned.chain(taken);
    let optional: Vec<_> = optional.filter(|(_, part, _)| target.has(part)).collect();
    for module in parsed.values_mut() {
        next = next.max(module.module.id.index() + 1);
        library.request_globals(module);
        wanted.extend(library.requested(module));
    }
    if has_workers {
        wanted.extend(find(WORKER_PRELUDE, true));
    }
    while let Some((name, specifier, source)) = wanted.pop() {
        if library.ids.contains_key(name) {
            continue;
        }
        let id = ModuleId::new(u32::try_from(next).expect("a program has fewer modules"));
        next += 1;
        library.ids.insert(name, id);
        let module = SourceModule {
            id,
            path: Path::new(specifier),
            source,
            source_type: SourceType::ts(),
            imports: &[],
        };
        if let Some(mut module) = parse(allocator, module, options, false, None, diagnostics) {
            module.is_library = true;
            library.request_globals(&mut module);
            if name == "buffer" && has_blobs {
                module.specifiers.insert(0, BLOB.to_owned());
            }
            if name == "process" {
                module.specifiers.insert(0, target.process().to_owned());
            }
            for (own, needed) in NEEDED {
                if *own == name {
                    module.specifiers.insert(0, (*needed).to_owned());
                }
            }
            for (own, part, _) in &optional {
                if *own == name {
                    module.specifiers.insert(0, (*part).to_owned());
                }
            }
            wanted.extend(library.requested(&module));
            parsed.insert(id, module);
        }
    }
    library
}

/// Whether any of these names is a word of the source, or a string of it if it has quotes.
fn mentions(source: &str, names: &[&str]) -> bool {
    let mut strings = names.iter().filter(|name| name.starts_with(['\'', '"']));
    if strings.any(|name| source.contains(name)) {
        return true;
    }
    source
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .any(|word| names.contains(&word))
}

/// Whether a module might use one of these exports of one of Node's modules.
fn takes(module: &Parsed<'_>, name: &str, exports: &[&str]) -> bool {
    let is_it = |specifier: &str| find(specifier, false).is_some_and(|it| it.0 == name);
    let passes_on = module.exports.iter().any(|(_, entry)| match entry {
        ExportEntry::Indirect(specifier, own) => {
            is_it(specifier) && (own == "default" || exports.contains(&&**own))
        }
        ExportEntry::Namespace(specifier) | ExportEntry::DeferredNamespace(specifier) => {
            is_it(specifier)
        }
        ExportEntry::Local(_) | ExportEntry::Default => false,
    });
    passes_on
        || module.stars.iter().any(|own| is_it(own))
        || module.dynamic.iter().any(|own| is_it(own))
        || module.imports.iter().any(|(symbol, (specifier, own))| {
            is_it(specifier)
                && match own {
                    ImportName::Named(own) if own != "default" => exports.contains(&&**own),
                    _ => module
                        .scoping
                        .get_resolved_references(*symbol)
                        .any(|reference| {
                            match module.nodes.parent_kind(reference.node_id()) {
                                AstKind::StaticMemberExpression(member) => {
                                    exports.contains(&member.property.name.as_str())
                                }
                                // The whole module goes somewhere.
                                _ => true,
                            }
                        }),
                }
        })
}

/// Whether a module takes `Blob` or `File`, or everything, from `node:buffer`.
fn imports_blobs(module: &Parsed<'_>) -> bool {
    let is_buffer = |specifier: &str| find(specifier, false).is_some_and(|it| it.0 == "buffer");
    module.stars.iter().any(|own| is_buffer(own))
        || module.imports.values().any(|(specifier, name)| {
            let takes = match name {
                ImportName::Named(name) => BLOB_NAMES.contains(&&**name),
                ImportName::Namespace | ImportName::DeferredNamespace | ImportName::Required => {
                    true
                }
            };
            takes && is_buffer(specifier)
        })
}
