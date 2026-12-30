//! Building a [`NativeProgram`] with cargo.
//!
//! The program is staged as a cargo workspace in [`BuildOptions::staging_dir`]: the runtime
//! (`trioxide_node`, or `trioxide_ecma` and `trioxide_host`, embedded in trioxide so an installed
//! copy needs no checkout), the numeric functions' crates, and the program itself. Its target
//! directory is kept, so only the first build compiles the runtime.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use trioxide_wasm::BuildError;

use crate::{
    NativeProgram, Runtime, parts, training,
    workspace::{self, io, package_table, runtime_manifest, write},
};

const NODE_MANIFEST: &str = include_str!("../../trioxide_node/Cargo.toml");
const ECMA_MANIFEST: &str = include_str!("../../trioxide_ecma/Cargo.toml");
const HOST_MANIFEST: &str = include_str!("../../trioxide_host/Cargo.toml");

/// `trioxide_node`'s sources. A test checks the list matches `crates/trioxide_node/src`.
const NODE_SOURCES: &[(&str, &str)] = &[
    (
        "convert.rs",
        include_str!("../../trioxide_node/src/convert.rs"),
    ),
    ("http.rs", include_str!("../../trioxide_node/src/http.rs")),
    ("lib.rs", include_str!("../../trioxide_node/src/lib.rs")),
    (
        "replicas.rs",
        include_str!("../../trioxide_node/src/replicas.rs"),
    ),
    ("url.rs", include_str!("../../trioxide_node/src/url.rs")),
];

/// `trioxide_ecma`'s sources. A test checks the list matches `crates/trioxide_ecma/src`.
const ECMA_SOURCES: &[(&str, &str)] = &[
    (
        "allocator.rs",
        include_str!("../../trioxide_ecma/src/allocator.rs"),
    ),
    ("array.rs", include_str!("../../trioxide_ecma/src/array.rs")),
    (
        "bigint.rs",
        include_str!("../../trioxide_ecma/src/bigint.rs"),
    ),
    (
        "builtins/array.rs",
        include_str!("../../trioxide_ecma/src/builtins/array.rs"),
    ),
    (
        "builtins/async_iterator.rs",
        include_str!("../../trioxide_ecma/src/builtins/async_iterator.rs"),
    ),
    (
        "builtins/atomics.rs",
        include_str!("../../trioxide_ecma/src/builtins/atomics.rs"),
    ),
    (
        "builtins/base64.rs",
        include_str!("../../trioxide_ecma/src/builtins/base64.rs"),
    ),
    (
        "builtins/bigint.rs",
        include_str!("../../trioxide_ecma/src/builtins/bigint.rs"),
    ),
    (
        "builtins/boolean.rs",
        include_str!("../../trioxide_ecma/src/builtins/boolean.rs"),
    ),
    (
        "builtins/collections.rs",
        include_str!("../../trioxide_ecma/src/builtins/collections.rs"),
    ),
    (
        "builtins/date.rs",
        include_str!("../../trioxide_ecma/src/builtins/date.rs"),
    ),
    (
        "builtins/direct.rs",
        include_str!("../../trioxide_ecma/src/builtins/direct.rs"),
    ),
    (
        "builtins/disposable.rs",
        include_str!("../../trioxide_ecma/src/builtins/disposable.rs"),
    ),
    (
        "builtins/errors.rs",
        include_str!("../../trioxide_ecma/src/builtins/errors.rs"),
    ),
    (
        "builtins/dom_exception.rs",
        include_str!("../../trioxide_ecma/src/builtins/dom_exception.rs"),
    ),
    (
        "builtins/events.rs",
        include_str!("../../trioxide_ecma/src/builtins/events.rs"),
    ),
    (
        "builtins/function.rs",
        include_str!("../../trioxide_ecma/src/builtins/function.rs"),
    ),
    (
        "builtins/global.rs",
        include_str!("../../trioxide_ecma/src/builtins/global.rs"),
    ),
    (
        "builtins/intl/case.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/case.rs"),
    ),
    (
        "builtins/intl/collator.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/collator.rs"),
    ),
    (
        "builtins/intl/data.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/data.rs"),
    ),
    (
        "builtins/intl/dates/calendar.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/calendar.rs"),
    ),
    (
        "builtins/intl/dates/format.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/format.rs"),
    ),
    (
        "builtins/intl/dates/mod.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/mod.rs"),
    ),
    (
        "builtins/intl/dates/pattern.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/pattern.rs"),
    ),
    (
        "builtins/intl/dates/range.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/range.rs"),
    ),
    (
        "builtins/intl/dates/temporal.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/temporal.rs"),
    ),
    (
        "builtins/intl/dates/zone.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/dates/zone.rs"),
    ),
    (
        "builtins/intl/decimal.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/decimal.rs"),
    ),
    (
        "builtins/intl/display_names.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/display_names.rs"),
    ),
    (
        "builtins/intl/duration.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/duration.rs"),
    ),
    (
        "builtins/intl/list.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/list.rs"),
    ),
    (
        "builtins/intl/locale.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/locale.rs"),
    ),
    (
        "builtins/intl/locales.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/locales.rs"),
    ),
    (
        "builtins/intl/mod.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/mod.rs"),
    ),
    (
        "builtins/intl/number.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/number.rs"),
    ),
    (
        "builtins/intl/number_format.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/number_format.rs"),
    ),
    (
        "builtins/intl/plural.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/plural.rs"),
    ),
    (
        "builtins/intl/relative_time.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/relative_time.rs"),
    ),
    (
        "builtins/intl/segmenter.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/segmenter.rs"),
    ),
    (
        "builtins/intl/tag.rs",
        include_str!("../../trioxide_ecma/src/builtins/intl/tag.rs"),
    ),
    (
        "builtins/iterator.rs",
        include_str!("../../trioxide_ecma/src/builtins/iterator.rs"),
    ),
    (
        "builtins/own_date.rs",
        include_str!("../../trioxide_ecma/src/builtins/own_date.rs"),
    ),
    (
        "builtins/known_date.rs",
        include_str!("../../trioxide_ecma/src/builtins/known_date.rs"),
    ),
    (
        "builtins/json.rs",
        include_str!("../../trioxide_ecma/src/builtins/json.rs"),
    ),
    (
        "builtins/math.rs",
        include_str!("../../trioxide_ecma/src/builtins/math.rs"),
    ),
    (
        "builtins/mod.rs",
        include_str!("../../trioxide_ecma/src/builtins/mod.rs"),
    ),
    (
        "builtins/message.rs",
        include_str!("../../trioxide_ecma/src/builtins/message.rs"),
    ),
    (
        "builtins/number.rs",
        include_str!("../../trioxide_ecma/src/builtins/number.rs"),
    ),
    (
        "builtins/object.rs",
        include_str!("../../trioxide_ecma/src/builtins/object.rs"),
    ),
    (
        "builtins/promise.rs",
        include_str!("../../trioxide_ecma/src/builtins/promise.rs"),
    ),
    (
        "builtins/reflect.rs",
        include_str!("../../trioxide_ecma/src/builtins/reflect.rs"),
    ),
    (
        "builtins/regexp/backtracking.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp/backtracking.rs"),
    ),
    (
        "builtins/regexp/held.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp/held.rs"),
    ),
    (
        "builtins/regexp/pattern.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp/pattern.rs"),
    ),
    (
        "builtins/regexp/rewrite.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp/rewrite.rs"),
    ),
    (
        "builtins/regexp/simple.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp/simple.rs"),
    ),
    (
        "builtins/regexp.rs",
        include_str!("../../trioxide_ecma/src/builtins/regexp.rs"),
    ),
    (
        "builtins/shadow_realm.rs",
        include_str!("../../trioxide_ecma/src/builtins/shadow_realm.rs"),
    ),
    (
        "builtins/shared_memory.rs",
        include_str!("../../trioxide_ecma/src/builtins/shared_memory.rs"),
    ),
    (
        "builtins/string.rs",
        include_str!("../../trioxide_ecma/src/builtins/string.rs"),
    ),
    (
        "builtins/structured_clone.rs",
        include_str!("../../trioxide_ecma/src/builtins/structured_clone.rs"),
    ),
    (
        "builtins/symbol.rs",
        include_str!("../../trioxide_ecma/src/builtins/symbol.rs"),
    ),
    (
        "builtins/temporal/duration.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/duration.rs"),
    ),
    (
        "builtins/temporal/fields.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/fields.rs"),
    ),
    (
        "builtins/temporal/instant.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/instant.rs"),
    ),
    (
        "builtins/temporal/locale.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/locale.rs"),
    ),
    (
        "builtins/temporal/mod.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/mod.rs"),
    ),
    (
        "builtins/temporal/now.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/now.rs"),
    ),
    (
        "builtins/temporal/options.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/options.rs"),
    ),
    (
        "builtins/temporal/plain_date.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/plain_date.rs"),
    ),
    (
        "builtins/temporal/plain_date_time.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/plain_date_time.rs"),
    ),
    (
        "builtins/temporal/plain_month_day.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/plain_month_day.rs"),
    ),
    (
        "builtins/temporal/plain_time.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/plain_time.rs"),
    ),
    (
        "builtins/temporal/plain_year_month.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/plain_year_month.rs"),
    ),
    (
        "builtins/temporal/provider.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/provider.rs"),
    ),
    (
        "builtins/temporal/zoned_date_time.rs",
        include_str!("../../trioxide_ecma/src/builtins/temporal/zoned_date_time.rs"),
    ),
    (
        "builtins/typed_array.rs",
        include_str!("../../trioxide_ecma/src/builtins/typed_array.rs"),
    ),
    (
        "builtins/typed_element.rs",
        include_str!("../../trioxide_ecma/src/builtins/typed_element.rs"),
    ),
    (
        "builtins/common.rs",
        include_str!("../../trioxide_ecma/src/builtins/common.rs"),
    ),
    (
        "builtins/visit.rs",
        include_str!("../../trioxide_ecma/src/builtins/visit.rs"),
    ),
    (
        "builtins/web.rs",
        include_str!("../../trioxide_ecma/src/builtins/web.rs"),
    ),
    (
        "builtins/wire.rs",
        include_str!("../../trioxide_ecma/src/builtins/wire.rs"),
    ),
    ("class.rs", include_str!("../../trioxide_ecma/src/class.rs")),
    (
        "closure.rs",
        include_str!("../../trioxide_ecma/src/closure.rs"),
    ),
    (
        "completion.rs",
        include_str!("../../trioxide_ecma/src/completion.rs"),
    ),
    (
        "context.rs",
        include_str!("../../trioxide_ecma/src/context.rs"),
    ),
    ("hooks.rs", include_str!("../../trioxide_ecma/src/hooks.rs")),
    ("clock.rs", include_str!("../../trioxide_ecma/src/clock.rs")),
    (
        "called.rs",
        include_str!("../../trioxide_ecma/src/called.rs"),
    ),
    (
        "coroutine.rs",
        include_str!("../../trioxide_ecma/src/coroutine.rs"),
    ),
    (
        "decorators.rs",
        include_str!("../../trioxide_ecma/src/decorators.rs"),
    ),
    (
        "disposable.rs",
        include_str!("../../trioxide_ecma/src/disposable.rs"),
    ),
    (
        "environment.rs",
        include_str!("../../trioxide_ecma/src/environment.rs"),
    ),
    ("error.rs", include_str!("../../trioxide_ecma/src/error.rs")),
    (
        "function.rs",
        include_str!("../../trioxide_ecma/src/function.rs"),
    ),
    (
        "console.rs",
        include_str!("../../trioxide_ecma/src/console.rs"),
    ),
    ("heap.rs", include_str!("../../trioxide_ecma/src/heap.rs")),
    ("host.rs", include_str!("../../trioxide_ecma/src/host.rs")),
    (
        "callers.rs",
        include_str!("../../trioxide_ecma/src/callers.rs"),
    ),
    (
        "html_dda.rs",
        include_str!("../../trioxide_ecma/src/html_dda.rs"),
    ),
    (
        "host/embedded.rs",
        include_str!("../../trioxide_ecma/src/host/embedded.rs"),
    ),
    (
        "host/timers.rs",
        include_str!("../../trioxide_ecma/src/host/timers.rs"),
    ),
    (
        "library.rs",
        include_str!("../../trioxide_ecma/src/library.rs"),
    ),
    (
        "module.rs",
        include_str!("../../trioxide_ecma/src/module.rs"),
    ),
    (
        "inspect.rs",
        include_str!("../../trioxide_ecma/src/inspect.rs"),
    ),
    ("face.rs", include_str!("../../trioxide_ecma/src/face.rs")),
    (
        "instance.rs",
        include_str!("../../trioxide_ecma/src/instance.rs"),
    ),
    (
        "interpret/code.rs",
        include_str!("../../trioxide_ecma/src/interpret/code.rs"),
    ),
    (
        "interpret/compile/class.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/class.rs"),
    ),
    (
        "interpret/compile/expression.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/expression.rs"),
    ),
    (
        "interpret/compile/function.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/function.rs"),
    ),
    (
        "interpret/compile/mod.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/mod.rs"),
    ),
    (
        "interpret/compile/pattern.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/pattern.rs"),
    ),
    (
        "interpret/compile/statement.rs",
        include_str!("../../trioxide_ecma/src/interpret/compile/statement.rs"),
    ),
    (
        "interpret/declarations.rs",
        include_str!("../../trioxide_ecma/src/interpret/declarations.rs"),
    ),
    (
        "interpret/machine.rs",
        include_str!("../../trioxide_ecma/src/interpret/machine.rs"),
    ),
    (
        "interpret/mod.rs",
        include_str!("../../trioxide_ecma/src/interpret/mod.rs"),
    ),
    (
        "interpret/names.rs",
        include_str!("../../trioxide_ecma/src/interpret/names.rs"),
    ),
    (
        "interpret/outside.rs",
        include_str!("../../trioxide_ecma/src/interpret/outside.rs"),
    ),
    (
        "interpret/text.rs",
        include_str!("../../trioxide_ecma/src/interpret/text.rs"),
    ),
    ("items.rs", include_str!("../../trioxide_ecma/src/items.rs")),
    ("boxed.rs", include_str!("../../trioxide_ecma/src/boxed.rs")),
    ("copy.rs", include_str!("../../trioxide_ecma/src/copy.rs")),
    (
        "js_value.rs",
        include_str!("../../trioxide_ecma/src/js_value.rs"),
    ),
    ("json.rs", include_str!("../../trioxide_ecma/src/json.rs")),
    (
        "keeping.rs",
        include_str!("../../trioxide_ecma/src/keeping.rs"),
    ),
    ("mixed.rs", include_str!("../../trioxide_ecma/src/mixed.rs")),
    ("list.rs", include_str!("../../trioxide_ecma/src/list.rs")),
    (
        "record.rs",
        include_str!("../../trioxide_ecma/src/record.rs"),
    ),
    (
        "renewed.rs",
        include_str!("../../trioxide_ecma/src/renewed.rs"),
    ),
    (
        "replicas.rs",
        include_str!("../../trioxide_ecma/src/replicas.rs"),
    ),
    ("table.rs", include_str!("../../trioxide_ecma/src/table.rs")),
    (
        "list/bigint.rs",
        include_str!("../../trioxide_ecma/src/list/bigint.rs"),
    ),
    (
        "list/callbacks.rs",
        include_str!("../../trioxide_ecma/src/list/callbacks.rs"),
    ),
    (
        "list/changes.rs",
        include_str!("../../trioxide_ecma/src/list/changes.rs"),
    ),
    (
        "list/copies.rs",
        include_str!("../../trioxide_ecma/src/list/copies.rs"),
    ),
    (
        "list/dense.rs",
        include_str!("../../trioxide_ecma/src/list/dense.rs"),
    ),
    (
        "list/held.rs",
        include_str!("../../trioxide_ecma/src/list/held.rs"),
    ),
    (
        "list/integer.rs",
        include_str!("../../trioxide_ecma/src/list/integer.rs"),
    ),
    (
        "list/view.rs",
        include_str!("../../trioxide_ecma/src/list/view.rs"),
    ),
    (
        "list/lent.rs",
        include_str!("../../trioxide_ecma/src/list/lent.rs"),
    ),
    (
        "list/local.rs",
        include_str!("../../trioxide_ecma/src/list/local.rs"),
    ),
    ("key.rs", include_str!("../../trioxide_ecma/src/key.rs")),
    ("name.rs", include_str!("../../trioxide_ecma/src/name.rs")),
    ("lib.rs", include_str!("../../trioxide_ecma/src/lib.rs")),
    (
        "object.rs",
        include_str!("../../trioxide_ecma/src/object.rs"),
    ),
    (
        "operations/compare.rs",
        include_str!("../../trioxide_ecma/src/operations/compare.rs"),
    ),
    (
        "operations/convert.rs",
        include_str!("../../trioxide_ecma/src/operations/convert.rs"),
    ),
    (
        "operations/iterate.rs",
        include_str!("../../trioxide_ecma/src/operations/iterate.rs"),
    ),
    (
        "operations/mod.rs",
        include_str!("../../trioxide_ecma/src/operations/mod.rs"),
    ),
    (
        "operations/object.rs",
        include_str!("../../trioxide_ecma/src/operations/object.rs"),
    ),
    (
        "operations/operand.rs",
        include_str!("../../trioxide_ecma/src/operations/operand.rs"),
    ),
    (
        "operations/operators.rs",
        include_str!("../../trioxide_ecma/src/operations/operators.rs"),
    ),
    (
        "operations/scope.rs",
        include_str!("../../trioxide_ecma/src/operations/scope.rs"),
    ),
    (
        "operations/sloppy.rs",
        include_str!("../../trioxide_ecma/src/operations/sloppy.rs"),
    ),
    (
        "parallel.rs",
        include_str!("../../trioxide_ecma/src/parallel.rs"),
    ),
    (
        "passed.rs",
        include_str!("../../trioxide_ecma/src/passed.rs"),
    ),
    ("path.rs", include_str!("../../trioxide_ecma/src/path.rs")),
    (
        "promise.rs",
        include_str!("../../trioxide_ecma/src/promise.rs"),
    ),
    (
        "lasting.rs",
        include_str!("../../trioxide_ecma/src/lasting.rs"),
    ),
    (
        "literal.rs",
        include_str!("../../trioxide_ecma/src/literal.rs"),
    ),
    (
        "loop_body.rs",
        include_str!("../../trioxide_ecma/src/loop_body.rs"),
    ),
    (
        "properties.rs",
        include_str!("../../trioxide_ecma/src/properties.rs"),
    ),
    ("proxy.rs", include_str!("../../trioxide_ecma/src/proxy.rs")),
    ("realm.rs", include_str!("../../trioxide_ecma/src/realm.rs")),
    ("site.rs", include_str!("../../trioxide_ecma/src/site.rs")),
    ("small.rs", include_str!("../../trioxide_ecma/src/small.rs")),
    (
        "string.rs",
        include_str!("../../trioxide_ecma/src/string.rs"),
    ),
    (
        "string/block.rs",
        include_str!("../../trioxide_ecma/src/string/block.rs"),
    ),
    (
        "string/utf8.rs",
        include_str!("../../trioxide_ecma/src/string/utf8.rs"),
    ),
    (
        "index_key.rs",
        include_str!("../../trioxide_ecma/src/index_key.rs"),
    ),
    ("tag.rs", include_str!("../../trioxide_ecma/src/tag.rs")),
    ("task.rs", include_str!("../../trioxide_ecma/src/task.rs")),
    ("text.rs", include_str!("../../trioxide_ecma/src/text.rs")),
    ("texts.rs", include_str!("../../trioxide_ecma/src/texts.rs")),
    (
        "text_writer.rs",
        include_str!("../../trioxide_ecma/src/text_writer.rs"),
    ),
    ("thin.rs", include_str!("../../trioxide_ecma/src/thin.rs")),
    (
        "thread.rs",
        include_str!("../../trioxide_ecma/src/thread.rs"),
    ),
    ("trace.rs", include_str!("../../trioxide_ecma/src/trace.rs")),
    (
        "typed_clone.rs",
        include_str!("../../trioxide_ecma/src/typed_clone.rs"),
    ),
    ("value.rs", include_str!("../../trioxide_ecma/src/value.rs")),
];

/// The locale data of `trioxide_ecma`, by the feature that needs it.
const ECMA_DATA: &[(&str, &str, &[u8])] = &[
    (
        "intl",
        "numbers.bin",
        include_bytes!("../../trioxide_ecma/data/numbers.bin"),
    ),
    (
        "intl-dates",
        "dates.bin",
        include_bytes!("../../trioxide_ecma/data/dates.bin"),
    ),
    (
        "intl-names",
        "names.bin",
        include_bytes!("../../trioxide_ecma/data/names.bin"),
    ),
];

/// `trioxide_host`'s sources. A test checks the list matches `crates/trioxide_host/src`.
const HOST_SOURCES: &[(&str, &str)] = &[
    (
        "assert.rs",
        include_str!("../../trioxide_host/src/assert.rs"),
    ),
    (
        "assert/calls.rs",
        include_str!("../../trioxide_host/src/assert/calls.rs"),
    ),
    (
        "assert/error.rs",
        include_str!("../../trioxide_host/src/assert/error.rs"),
    ),
    (
        "asymmetric/site.rs",
        include_str!("../../trioxide_host/src/asymmetric/site.rs"),
    ),
    (
        "asymmetric/site/ciphers.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/ciphers.rs"),
    ),
    (
        "asymmetric/site/encodings.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/encodings.rs"),
    ),
    (
        "asymmetric/site/exchange.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/exchange.rs"),
    ),
    (
        "asymmetric/site/generate.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/generate.rs"),
    ),
    (
        "asymmetric/site/jwk.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/jwk.rs"),
    ),
    (
        "asymmetric/site/signatures.rs",
        include_str!("../../trioxide_host/src/asymmetric/site/signatures.rs"),
    ),
    (
        "async_context.rs",
        include_str!("../../trioxide_host/src/async_context.rs"),
    ),
    (
        "asymmetric.rs",
        include_str!("../../trioxide_host/src/asymmetric.rs"),
    ),
    (
        "asymmetric/curve448.rs",
        include_str!("../../trioxide_host/src/asymmetric/curve448.rs"),
    ),
    (
        "asymmetric/curves.rs",
        include_str!("../../trioxide_host/src/asymmetric/curves.rs"),
    ),
    (
        "asymmetric/groups.rs",
        include_str!("../../trioxide_host/src/asymmetric/groups.rs"),
    ),
    (
        "asymmetric/keys.rs",
        include_str!("../../trioxide_host/src/asymmetric/keys.rs"),
    ),
    (
        "asymmetric/pss.rs",
        include_str!("../../trioxide_host/src/asymmetric/pss.rs"),
    ),
    (
        "asymmetric/rsa.rs",
        include_str!("../../trioxide_host/src/asymmetric/rsa.rs"),
    ),
    (
        "async_resource.rs",
        include_str!("../../trioxide_host/src/async_resource.rs"),
    ),
    (
        "async_hooks.rs",
        include_str!("../../trioxide_host/src/async_hooks.rs"),
    ),
    ("blob.rs", include_str!("../../trioxide_host/src/blob.rs")),
    (
        "blob/files.rs",
        include_str!("../../trioxide_host/src/blob/files.rs"),
    ),
    (
        "blob/parts.rs",
        include_str!("../../trioxide_host/src/blob/parts.rs"),
    ),
    (
        "blob/reading.rs",
        include_str!("../../trioxide_host/src/blob/reading.rs"),
    ),
    (
        "blob/urls.rs",
        include_str!("../../trioxide_host/src/blob/urls.rs"),
    ),
    (
        "blocklist.rs",
        include_str!("../../trioxide_host/src/blocklist.rs"),
    ),
    (
        "brotli.rs",
        include_str!("../../trioxide_host/src/brotli.rs"),
    ),
    (
        "buffer.rs",
        include_str!("../../trioxide_host/src/buffer.rs"),
    ),
    (
        "buffer/encoding.rs",
        include_str!("../../trioxide_host/src/buffer/encoding.rs"),
    ),
    (
        "buffer/make.rs",
        include_str!("../../trioxide_host/src/buffer/make.rs"),
    ),
    (
        "buffer/methods.rs",
        include_str!("../../trioxide_host/src/buffer/methods.rs"),
    ),
    (
        "buffer/numbers.rs",
        include_str!("../../trioxide_host/src/buffer/numbers.rs"),
    ),
    ("bytes.rs", include_str!("../../trioxide_host/src/bytes.rs")),
    ("child.rs", include_str!("../../trioxide_host/src/child.rs")),
    (
        "child_process.rs",
        include_str!("../../trioxide_host/src/child_process.rs"),
    ),
    (
        "child_process/child.rs",
        include_str!("../../trioxide_host/src/child_process/child.rs"),
    ),
    (
        "child_process/output.rs",
        include_str!("../../trioxide_host/src/child_process/output.rs"),
    ),
    (
        "cluster.rs",
        include_str!("../../trioxide_host/src/cluster.rs"),
    ),
    (
        "cluster/primary.rs",
        include_str!("../../trioxide_host/src/cluster/primary.rs"),
    ),
    (
        "cluster/servers.rs",
        include_str!("../../trioxide_host/src/cluster/servers.rs"),
    ),
    (
        "cluster/worker.rs",
        include_str!("../../trioxide_host/src/cluster/worker.rs"),
    ),
    ("codec.rs", include_str!("../../trioxide_host/src/codec.rs")),
    (
        "common.rs",
        include_str!("../../trioxide_host/src/common.rs"),
    ),
    (
        "commonjs.rs",
        include_str!("../../trioxide_host/src/commonjs.rs"),
    ),
    (
        "commonjs/resolve.rs",
        include_str!("../../trioxide_host/src/commonjs/resolve.rs"),
    ),
    (
        "compression.rs",
        include_str!("../../trioxide_host/src/compression.rs"),
    ),
    (
        "compression/constants.rs",
        include_str!("../../trioxide_host/src/compression/constants.rs"),
    ),
    (
        "compression/formats.rs",
        include_str!("../../trioxide_host/src/compression/formats.rs"),
    ),
    (
        "compression/one_step.rs",
        include_str!("../../trioxide_host/src/compression/one_step.rs"),
    ),
    (
        "compression/stream.rs",
        include_str!("../../trioxide_host/src/compression/stream.rs"),
    ),
    (
        "console.rs",
        include_str!("../../trioxide_host/src/console.rs"),
    ),
    (
        "constants.rs",
        include_str!("../../trioxide_host/src/constants.rs"),
    ),
    (
        "credentials.rs",
        include_str!("../../trioxide_host/src/credentials.rs"),
    ),
    (
        "crypto.rs",
        include_str!("../../trioxide_host/src/crypto.rs"),
    ),
    (
        "crypto/cipher.rs",
        include_str!("../../trioxide_host/src/crypto/cipher.rs"),
    ),
    (
        "crypto/ciphers.rs",
        include_str!("../../trioxide_host/src/crypto/ciphers.rs"),
    ),
    (
        "crypto/common.rs",
        include_str!("../../trioxide_host/src/crypto/common.rs"),
    ),
    (
        "crypto/derive.rs",
        include_str!("../../trioxide_host/src/crypto/derive.rs"),
    ),
    (
        "crypto/digests.rs",
        include_str!("../../trioxide_host/src/crypto/digests.rs"),
    ),
    (
        "crypto/hash.rs",
        include_str!("../../trioxide_host/src/crypto/hash.rs"),
    ),
    (
        "crypto/keys.rs",
        include_str!("../../trioxide_host/src/crypto/keys.rs"),
    ),
    (
        "crypto/random.rs",
        include_str!("../../trioxide_host/src/crypto/random.rs"),
    ),
    (
        "crypto/streams.rs",
        include_str!("../../trioxide_host/src/crypto/streams.rs"),
    ),
    (
        "crypto/web.rs",
        include_str!("../../trioxide_host/src/crypto/web.rs"),
    ),
    (
        "crypto/web_key.rs",
        include_str!("../../trioxide_host/src/crypto/web_key.rs"),
    ),
    (
        "cursor.rs",
        include_str!("../../trioxide_host/src/cursor.rs"),
    ),
    ("dgram.rs", include_str!("../../trioxide_host/src/dgram.rs")),
    (
        "dgram/state.rs",
        include_str!("../../trioxide_host/src/dgram/state.rs"),
    ),
    (
        "diagnostics.rs",
        include_str!("../../trioxide_host/src/diagnostics.rs"),
    ),
    (
        "dns/query.rs",
        include_str!("../../trioxide_host/src/dns/query.rs"),
    ),
    (
        "dns/resolver.rs",
        include_str!("../../trioxide_host/src/dns/resolver.rs"),
    ),
    (
        "dns/system.rs",
        include_str!("../../trioxide_host/src/dns/system.rs"),
    ),
    (
        "domain.rs",
        include_str!("../../trioxide_host/src/domain.rs"),
    ),
    (
        "duplexify.rs",
        include_str!("../../trioxide_host/src/duplexify.rs"),
    ),
    (
        "errors.rs",
        include_str!("../../trioxide_host/src/errors.rs"),
    ),
    (
        "exchange.rs",
        include_str!("../../trioxide_host/src/exchange.rs"),
    ),
    ("fetch.rs", include_str!("../../trioxide_host/src/fetch.rs")),
    (
        "fetch/body.rs",
        include_str!("../../trioxide_host/src/fetch/body.rs"),
    ),
    (
        "fetch/form_data.rs",
        include_str!("../../trioxide_host/src/fetch/form_data.rs"),
    ),
    (
        "fetch/headers.rs",
        include_str!("../../trioxide_host/src/fetch/headers.rs"),
    ),
    (
        "fetch/mime.rs",
        include_str!("../../trioxide_host/src/fetch/mime.rs"),
    ),
    (
        "fetch/request.rs",
        include_str!("../../trioxide_host/src/fetch/request.rs"),
    ),
    (
        "fetch/response.rs",
        include_str!("../../trioxide_host/src/fetch/response.rs"),
    ),
    (
        "fetch_client.rs",
        include_str!("../../trioxide_host/src/fetch_client.rs"),
    ),
    (
        "fetch_client/connection.rs",
        include_str!("../../trioxide_host/src/fetch_client/connection.rs"),
    ),
    (
        "fetch_client/decode.rs",
        include_str!("../../trioxide_host/src/fetch_client/decode.rs"),
    ),
    (
        "fetch_client/digest.rs",
        include_str!("../../trioxide_host/src/fetch_client/digest.rs"),
    ),
    (
        "fetch_client/errors.rs",
        include_str!("../../trioxide_host/src/fetch_client/errors.rs"),
    ),
    (
        "fetch_client/exchange.rs",
        include_str!("../../trioxide_host/src/fetch_client/exchange.rs"),
    ),
    (
        "fetch_client/opening.rs",
        include_str!("../../trioxide_host/src/fetch_client/opening.rs"),
    ),
    (
        "fetch_client/referrer.rs",
        include_str!("../../trioxide_host/src/fetch_client/referrer.rs"),
    ),
    (
        "fetch_client/run.rs",
        include_str!("../../trioxide_host/src/fetch_client/run.rs"),
    ),
    (
        "fetch_client/schemes.rs",
        include_str!("../../trioxide_host/src/fetch_client/schemes.rs"),
    ),
    (
        "fetch_client/timing.rs",
        include_str!("../../trioxide_host/src/fetch_client/timing.rs"),
    ),
    (
        "file_url.rs",
        include_str!("../../trioxide_host/src/file_url.rs"),
    ),
    (
        "fs/arguments.rs",
        include_str!("../../trioxide_host/src/fs/arguments.rs"),
    ),
    (
        "fs/copy.rs",
        include_str!("../../trioxide_host/src/fs/copy.rs"),
    ),
    (
        "fs/directory.rs",
        include_str!("../../trioxide_host/src/fs/directory.rs"),
    ),
    (
        "fs/entries.rs",
        include_str!("../../trioxide_host/src/fs/entries.rs"),
    ),
    (
        "fs/failure.rs",
        include_str!("../../trioxide_host/src/fs/failure.rs"),
    ),
    (
        "fs/files.rs",
        include_str!("../../trioxide_host/src/fs/files.rs"),
    ),
    (
        "fs/find.rs",
        include_str!("../../trioxide_host/src/fs/find.rs"),
    ),
    (
        "fs/handle.rs",
        include_str!("../../trioxide_host/src/fs/handle.rs"),
    ),
    (
        "fs/operation.rs",
        include_str!("../../trioxide_host/src/fs/operation.rs"),
    ),
    (
        "fs/path.rs",
        include_str!("../../trioxide_host/src/fs/path.rs"),
    ),
    (
        "fs/prepare.rs",
        include_str!("../../trioxide_host/src/fs/prepare.rs"),
    ),
    (
        "fs/promises.rs",
        include_str!("../../trioxide_host/src/fs/promises.rs"),
    ),
    (
        "fs/stats.rs",
        include_str!("../../trioxide_host/src/fs/stats.rs"),
    ),
    (
        "fs/streams.rs",
        include_str!("../../trioxide_host/src/fs/streams.rs"),
    ),
    (
        "fs/watch.rs",
        include_str!("../../trioxide_host/src/fs/watch.rs"),
    ),
    (
        "fs/watch/iterate.rs",
        include_str!("../../trioxide_host/src/fs/watch/iterate.rs"),
    ),
    (
        "fs/watch/poll.rs",
        include_str!("../../trioxide_host/src/fs/watch/poll.rs"),
    ),
    (
        "fs/watch/system.rs",
        include_str!("../../trioxide_host/src/fs/watch/system.rs"),
    ),
    (
        "fs/watch/tree.rs",
        include_str!("../../trioxide_host/src/fs/watch/tree.rs"),
    ),
    ("glob.rs", include_str!("../../trioxide_host/src/glob.rs")),
    (
        "hidden.rs",
        include_str!("../../trioxide_host/src/hidden.rs"),
    ),
    (
        "histogram/class.rs",
        include_str!("../../trioxide_host/src/histogram/class.rs"),
    ),
    (
        "inspector.rs",
        include_str!("../../trioxide_host/src/inspector.rs"),
    ),
    ("ipc.rs", include_str!("../../trioxide_host/src/ipc.rs")),
    (
        "ipc/handles.rs",
        include_str!("../../trioxide_host/src/ipc/handles.rs"),
    ),
    (
        "ipc/state.rs",
        include_str!("../../trioxide_host/src/ipc/state.rs"),
    ),
    (
        "messaging/broadcast.rs",
        include_str!("../../trioxide_host/src/messaging/broadcast.rs"),
    ),
    (
        "messaging/end.rs",
        include_str!("../../trioxide_host/src/messaging/end.rs"),
    ),
    (
        "messaging/event_target.rs",
        include_str!("../../trioxide_host/src/messaging/event_target.rs"),
    ),
    (
        "messaging/handle.rs",
        include_str!("../../trioxide_host/src/messaging/handle.rs"),
    ),
    (
        "messaging/port.rs",
        include_str!("../../trioxide_host/src/messaging/port.rs"),
    ),
    (
        "module.rs",
        include_str!("../../trioxide_host/src/module.rs"),
    ),
    (
        "navigator.rs",
        include_str!("../../trioxide_host/src/navigator.rs"),
    ),
    (
        "optional.rs",
        include_str!("../../trioxide_host/src/optional.rs"),
    ),
    (
        "package_json.rs",
        include_str!("../../trioxide_host/src/package_json.rs"),
    ),
    ("path.rs", include_str!("../../trioxide_host/src/path.rs")),
    (
        "path/posix.rs",
        include_str!("../../trioxide_host/src/path/posix.rs"),
    ),
    (
        "path/win32.rs",
        include_str!("../../trioxide_host/src/path/win32.rs"),
    ),
    (
        "performance/entry.rs",
        include_str!("../../trioxide_host/src/performance/entry.rs"),
    ),
    (
        "performance/node_timing.rs",
        include_str!("../../trioxide_host/src/performance/node_timing.rs"),
    ),
    (
        "performance/resource.rs",
        include_str!("../../trioxide_host/src/performance/resource.rs"),
    ),
    (
        "performance/timeline.rs",
        include_str!("../../trioxide_host/src/performance/timeline.rs"),
    ),
    (
        "performance/timerify.rs",
        include_str!("../../trioxide_host/src/performance/timerify.rs"),
    ),
    (
        "performance/user_timing.rs",
        include_str!("../../trioxide_host/src/performance/user_timing.rs"),
    ),
    (
        "process/env_file.rs",
        include_str!("../../trioxide_host/src/process/env_file.rs"),
    ),
    (
        "process/events.rs",
        include_str!("../../trioxide_host/src/process/events.rs"),
    ),
    (
        "process/finalization.rs",
        include_str!("../../trioxide_host/src/process/finalization.rs"),
    ),
    (
        "process/input.rs",
        include_str!("../../trioxide_host/src/process/input.rs"),
    ),
    (
        "process/no_system.rs",
        include_str!("../../trioxide_host/src/process/no_system.rs"),
    ),
    (
        "process/output.rs",
        include_str!("../../trioxide_host/src/process/output.rs"),
    ),
    (
        "process/system.rs",
        include_str!("../../trioxide_host/src/process/system.rs"),
    ),
    (
        "punycode.rs",
        include_str!("../../trioxide_host/src/punycode.rs"),
    ),
    (
        "querystring.rs",
        include_str!("../../trioxide_host/src/querystring.rs"),
    ),
    (
        "readline.rs",
        include_str!("../../trioxide_host/src/readline.rs"),
    ),
    (
        "readline/edit.rs",
        include_str!("../../trioxide_host/src/readline/edit.rs"),
    ),
    (
        "readline/interface.rs",
        include_str!("../../trioxide_host/src/readline/interface.rs"),
    ),
    (
        "readline/keys.rs",
        include_str!("../../trioxide_host/src/readline/keys.rs"),
    ),
    (
        "readline/promises.rs",
        include_str!("../../trioxide_host/src/readline/promises.rs"),
    ),
    ("sea.rs", include_str!("../../trioxide_host/src/sea.rs")),
    (
        "source_map.rs",
        include_str!("../../trioxide_host/src/source_map.rs"),
    ),
    (
        "sqlite/backup.rs",
        include_str!("../../trioxide_host/src/sqlite/backup.rs"),
    ),
    (
        "sqlite/database.rs",
        include_str!("../../trioxide_host/src/sqlite/database.rs"),
    ),
    (
        "sqlite/statement.rs",
        include_str!("../../trioxide_host/src/sqlite/statement.rs"),
    ),
    (
        "string_decoder.rs",
        include_str!("../../trioxide_host/src/string_decoder.rs"),
    ),
    (
        "terminal.rs",
        include_str!("../../trioxide_host/src/terminal.rs"),
    ),
    (
        "test_runner.rs",
        include_str!("../../trioxide_host/src/test_runner.rs"),
    ),
    (
        "test_runner/assertions.rs",
        include_str!("../../trioxide_host/src/test_runner/assertions.rs"),
    ),
    (
        "test_runner/context.rs",
        include_str!("../../trioxide_host/src/test_runner/context.rs"),
    ),
    (
        "test_runner/failure.rs",
        include_str!("../../trioxide_host/src/test_runner/failure.rs"),
    ),
    (
        "test_runner/harness.rs",
        include_str!("../../trioxide_host/src/test_runner/harness.rs"),
    ),
    (
        "test_runner/mock.rs",
        include_str!("../../trioxide_host/src/test_runner/mock.rs"),
    ),
    (
        "test_runner/options.rs",
        include_str!("../../trioxide_host/src/test_runner/options.rs"),
    ),
    (
        "test_runner/plan.rs",
        include_str!("../../trioxide_host/src/test_runner/plan.rs"),
    ),
    (
        "test_runner/promises.rs",
        include_str!("../../trioxide_host/src/test_runner/promises.rs"),
    ),
    (
        "test_runner/reporters.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters.rs"),
    ),
    (
        "test_runner/reporters/dot.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/dot.rs"),
    ),
    (
        "test_runner/reporters/format.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/format.rs"),
    ),
    (
        "test_runner/reporters/junit.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/junit.rs"),
    ),
    (
        "test_runner/reporters/lcov.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/lcov.rs"),
    ),
    (
        "test_runner/reporters/spec.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/spec.rs"),
    ),
    (
        "test_runner/reporters/tap.rs",
        include_str!("../../trioxide_host/src/test_runner/reporters/tap.rs"),
    ),
    (
        "test_runner/scope.rs",
        include_str!("../../trioxide_host/src/test_runner/scope.rs"),
    ),
    (
        "test_runner/snapshot.rs",
        include_str!("../../trioxide_host/src/test_runner/snapshot.rs"),
    ),
    (
        "test_runner/stream.rs",
        include_str!("../../trioxide_host/src/test_runner/stream.rs"),
    ),
    (
        "test_runner/test.rs",
        include_str!("../../trioxide_host/src/test_runner/test.rs"),
    ),
    (
        "test_runner/test/run.rs",
        include_str!("../../trioxide_host/src/test_runner/test/run.rs"),
    ),
    (
        "test_timers.rs",
        include_str!("../../trioxide_host/src/test_timers.rs"),
    ),
    (
        "timers.rs",
        include_str!("../../trioxide_host/src/timers.rs"),
    ),
    (
        "trace_events.rs",
        include_str!("../../trioxide_host/src/trace_events.rs"),
    ),
    (
        "url/functions.rs",
        include_str!("../../trioxide_host/src/url/functions.rs"),
    ),
    (
        "url/legacy.rs",
        include_str!("../../trioxide_host/src/url/legacy.rs"),
    ),
    (
        "util/colors.rs",
        include_str!("../../trioxide_host/src/util/colors.rs"),
    ),
    (
        "util/comparisons.rs",
        include_str!("../../trioxide_host/src/util/comparisons.rs"),
    ),
    (
        "util/debuglog.rs",
        include_str!("../../trioxide_host/src/util/debuglog.rs"),
    ),
    (
        "util/deprecate.rs",
        include_str!("../../trioxide_host/src/util/deprecate.rs"),
    ),
    (
        "util/diff.rs",
        include_str!("../../trioxide_host/src/util/diff.rs"),
    ),
    (
        "util/mime.rs",
        include_str!("../../trioxide_host/src/util/mime.rs"),
    ),
    (
        "util/parse_args.rs",
        include_str!("../../trioxide_host/src/util/parse_args.rs"),
    ),
    (
        "util/parse_env.rs",
        include_str!("../../trioxide_host/src/util/parse_env.rs"),
    ),
    (
        "util/promises.rs",
        include_str!("../../trioxide_host/src/util/promises.rs"),
    ),
    (
        "util/style.rs",
        include_str!("../../trioxide_host/src/util/style.rs"),
    ),
    (
        "util/system_errors.rs",
        include_str!("../../trioxide_host/src/util/system_errors.rs"),
    ),
    (
        "util/types.rs",
        include_str!("../../trioxide_host/src/util/types.rs"),
    ),
    ("v8.rs", include_str!("../../trioxide_host/src/v8.rs")),
    (
        "warning.rs",
        include_str!("../../trioxide_host/src/warning.rs"),
    ),
    (
        "web_crypto.rs",
        include_str!("../../trioxide_host/src/web_crypto.rs"),
    ),
    (
        "web_crypto/keys.rs",
        include_str!("../../trioxide_host/src/web_crypto/keys.rs"),
    ),
    (
        "web_crypto/symmetric.rs",
        include_str!("../../trioxide_host/src/web_crypto/symmetric.rs"),
    ),
    (
        "web_crypto/webidl.rs",
        include_str!("../../trioxide_host/src/web_crypto/webidl.rs"),
    ),
    (
        "web_events.rs",
        include_str!("../../trioxide_host/src/web_events.rs"),
    ),
    (
        "webidl.rs",
        include_str!("../../trioxide_host/src/webidl.rs"),
    ),
    (
        "websocket.rs",
        include_str!("../../trioxide_host/src/websocket.rs"),
    ),
    (
        "websocket/class.rs",
        include_str!("../../trioxide_host/src/websocket/class.rs"),
    ),
    (
        "websocket/connection.rs",
        include_str!("../../trioxide_host/src/websocket/connection.rs"),
    ),
    (
        "websocket/frames.rs",
        include_str!("../../trioxide_host/src/websocket/frames.rs"),
    ),
    (
        "worker_threads.rs",
        include_str!("../../trioxide_host/src/worker_threads.rs"),
    ),
    (
        "worker_threads/errors.rs",
        include_str!("../../trioxide_host/src/worker_threads/errors.rs"),
    ),
    (
        "worker_threads/stdio.rs",
        include_str!("../../trioxide_host/src/worker_threads/stdio.rs"),
    ),
    (
        "worker_threads/threads.rs",
        include_str!("../../trioxide_host/src/worker_threads/threads.rs"),
    ),
    (
        "worker_threads/worker.rs",
        include_str!("../../trioxide_host/src/worker_threads/worker.rs"),
    ),
    (
        "workers.rs",
        include_str!("../../trioxide_host/src/workers.rs"),
    ),
    (
        "web_adapters.rs",
        include_str!("../../trioxide_host/src/web_adapters.rs"),
    ),
    (
        "web_classes.rs",
        include_str!("../../trioxide_host/src/web_classes.rs"),
    ),
    (
        "web_streams.rs",
        include_str!("../../trioxide_host/src/web_streams.rs"),
    ),
    (
        "web_streams/bytes.rs",
        include_str!("../../trioxide_host/src/web_streams/bytes.rs"),
    ),
    (
        "web_streams/common.rs",
        include_str!("../../trioxide_host/src/web_streams/common.rs"),
    ),
    (
        "web_streams/iterate.rs",
        include_str!("../../trioxide_host/src/web_streams/iterate.rs"),
    ),
    (
        "web_streams/pipe.rs",
        include_str!("../../trioxide_host/src/web_streams/pipe.rs"),
    ),
    (
        "web_streams/readable.rs",
        include_str!("../../trioxide_host/src/web_streams/readable.rs"),
    ),
    (
        "web_streams/reader.rs",
        include_str!("../../trioxide_host/src/web_streams/reader.rs"),
    ),
    (
        "web_streams/tee.rs",
        include_str!("../../trioxide_host/src/web_streams/tee.rs"),
    ),
    (
        "web_streams/transform.rs",
        include_str!("../../trioxide_host/src/web_streams/transform.rs"),
    ),
    (
        "web_streams/writable.rs",
        include_str!("../../trioxide_host/src/web_streams/writable.rs"),
    ),
    (
        "web_transfer.rs",
        include_str!("../../trioxide_host/src/web_transfer.rs"),
    ),
    (
        "workers/classes.rs",
        include_str!("../../trioxide_host/src/workers/classes.rs"),
    ),
    (
        "workers/engine.rs",
        include_str!("../../trioxide_host/src/workers/engine.rs"),
    ),
    (
        "workers/modules.rs",
        include_str!("../../trioxide_host/src/workers/modules.rs"),
    ),
    (
        "workers/proxy.rs",
        include_str!("../../trioxide_host/src/workers/proxy.rs"),
    ),
    (
        "workers/streams.rs",
        include_str!("../../trioxide_host/src/workers/streams.rs"),
    ),
    (
        "workers/to_engine.rs",
        include_str!("../../trioxide_host/src/workers/to_engine.rs"),
    ),
    (
        "workers/to_program.rs",
        include_str!("../../trioxide_host/src/workers/to_program.rs"),
    ),
    ("x509.rs", include_str!("../../trioxide_host/src/x509.rs")),
    (
        "x509/site.rs",
        include_str!("../../trioxide_host/src/x509/site.rs"),
    ),
    ("zlib.rs", include_str!("../../trioxide_host/src/zlib.rs")),
    ("zstd.rs", include_str!("../../trioxide_host/src/zstd.rs")),
    (
        "deflate.rs",
        include_str!("../../trioxide_host/src/deflate.rs"),
    ),
    ("dns.rs", include_str!("../../trioxide_host/src/dns.rs")),
    (
        "stream_consumers.rs",
        include_str!("../../trioxide_host/src/stream_consumers.rs"),
    ),
    (
        "streams.rs",
        include_str!("../../trioxide_host/src/streams.rs"),
    ),
    (
        "streams/finished.rs",
        include_str!("../../trioxide_host/src/streams/finished.rs"),
    ),
    (
        "streams/iterate.rs",
        include_str!("../../trioxide_host/src/streams/iterate.rs"),
    ),
    (
        "streams/operators.rs",
        include_str!("../../trioxide_host/src/streams/operators.rs"),
    ),
    (
        "streams/pipe.rs",
        include_str!("../../trioxide_host/src/streams/pipe.rs"),
    ),
    (
        "streams/pipeline.rs",
        include_str!("../../trioxide_host/src/streams/pipeline.rs"),
    ),
    (
        "streams/readable.rs",
        include_str!("../../trioxide_host/src/streams/readable.rs"),
    ),
    (
        "streams/state.rs",
        include_str!("../../trioxide_host/src/streams/state.rs"),
    ),
    (
        "streams/classes.rs",
        include_str!("../../trioxide_host/src/streams/classes.rs"),
    ),
    (
        "streams/failures.rs",
        include_str!("../../trioxide_host/src/streams/failures.rs"),
    ),
    (
        "streams/legacy.rs",
        include_str!("../../trioxide_host/src/streams/legacy.rs"),
    ),
    (
        "streams/web.rs",
        include_str!("../../trioxide_host/src/streams/web.rs"),
    ),
    (
        "streams/writable.rs",
        include_str!("../../trioxide_host/src/streams/writable.rs"),
    ),
    (
        "events.rs",
        include_str!("../../trioxide_host/src/events.rs"),
    ),
    (
        "events/waiting.rs",
        include_str!("../../trioxide_host/src/events/waiting.rs"),
    ),
    (
        "functions.rs",
        include_str!("../../trioxide_host/src/functions.rs"),
    ),
    (
        "failure.rs",
        include_str!("../../trioxide_host/src/failure.rs"),
    ),
    ("fs.rs", include_str!("../../trioxide_host/src/fs.rs")),
    (
        "fs/unix.rs",
        include_str!("../../trioxide_host/src/fs/unix.rs"),
    ),
    (
        "fs/windows.rs",
        include_str!("../../trioxide_host/src/fs/windows.rs"),
    ),
    (
        "global.rs",
        include_str!("../../trioxide_host/src/global.rs"),
    ),
    ("held.rs", include_str!("../../trioxide_host/src/held.rs")),
    (
        "histogram.rs",
        include_str!("../../trioxide_host/src/histogram.rs"),
    ),
    ("http.rs", include_str!("../../trioxide_host/src/http.rs")),
    (
        "access.rs",
        include_str!("../../trioxide_host/src/access.rs"),
    ),
    ("http1.rs", include_str!("../../trioxide_host/src/http1.rs")),
    (
        "http1/connection.rs",
        include_str!("../../trioxide_host/src/http1/connection.rs"),
    ),
    (
        "http1/head.rs",
        include_str!("../../trioxide_host/src/http1/head.rs"),
    ),
    (
        "http1/incoming.rs",
        include_str!("../../trioxide_host/src/http1/incoming.rs"),
    ),
    (
        "http1/outgoing.rs",
        include_str!("../../trioxide_host/src/http1/outgoing.rs"),
    ),
    (
        "http1/response.rs",
        include_str!("../../trioxide_host/src/http1/response.rs"),
    ),
    (
        "http1/server.rs",
        include_str!("../../trioxide_host/src/http1/server.rs"),
    ),
    (
        "http1/state.rs",
        include_str!("../../trioxide_host/src/http1/state.rs"),
    ),
    (
        "http1_client.rs",
        include_str!("../../trioxide_host/src/http1_client.rs"),
    ),
    (
        "http1_client/agent.rs",
        include_str!("../../trioxide_host/src/http1_client/agent.rs"),
    ),
    (
        "http1_client/client.rs",
        include_str!("../../trioxide_host/src/http1_client/client.rs"),
    ),
    ("https.rs", include_str!("../../trioxide_host/src/https.rs")),
    ("http2.rs", include_str!("../../trioxide_host/src/http2.rs")),
    (
        "http2/compat.rs",
        include_str!("../../trioxide_host/src/http2/compat.rs"),
    ),
    (
        "http2/connection.rs",
        include_str!("../../trioxide_host/src/http2/connection.rs"),
    ),
    (
        "http2/constants.rs",
        include_str!("../../trioxide_host/src/http2/constants.rs"),
    ),
    (
        "http2/errors.rs",
        include_str!("../../trioxide_host/src/http2/errors.rs"),
    ),
    (
        "http2/headers.rs",
        include_str!("../../trioxide_host/src/http2/headers.rs"),
    ),
    (
        "http2/protocol.rs",
        include_str!("../../trioxide_host/src/http2/protocol.rs"),
    ),
    (
        "http2/protocol/frame.rs",
        include_str!("../../trioxide_host/src/http2/protocol/frame.rs"),
    ),
    (
        "http2/protocol/hpack.rs",
        include_str!("../../trioxide_host/src/http2/protocol/hpack.rs"),
    ),
    (
        "http2/protocol/huffman.rs",
        include_str!("../../trioxide_host/src/http2/protocol/huffman.rs"),
    ),
    (
        "http2/protocol/messaging.rs",
        include_str!("../../trioxide_host/src/http2/protocol/messaging.rs"),
    ),
    (
        "http2/protocol/session.rs",
        include_str!("../../trioxide_host/src/http2/protocol/session.rs"),
    ),
    (
        "http2/protocol/session/receive.rs",
        include_str!("../../trioxide_host/src/http2/protocol/session/receive.rs"),
    ),
    (
        "http2/protocol/session/send.rs",
        include_str!("../../trioxide_host/src/http2/protocol/session/send.rs"),
    ),
    (
        "http2/protocol/session/tests.rs",
        include_str!("../../trioxide_host/src/http2/protocol/session/tests.rs"),
    ),
    (
        "http2/protocol/stream.rs",
        include_str!("../../trioxide_host/src/http2/protocol/stream.rs"),
    ),
    (
        "http2/server.rs",
        include_str!("../../trioxide_host/src/http2/server.rs"),
    ),
    (
        "http2/session.rs",
        include_str!("../../trioxide_host/src/http2/session.rs"),
    ),
    (
        "http2/settings.rs",
        include_str!("../../trioxide_host/src/http2/settings.rs"),
    ),
    (
        "http2/state.rs",
        include_str!("../../trioxide_host/src/http2/state.rs"),
    ),
    (
        "http2/stream.rs",
        include_str!("../../trioxide_host/src/http2/stream.rs"),
    ),
    (
        "http2/timeout.rs",
        include_str!("../../trioxide_host/src/http2/timeout.rs"),
    ),
    (
        "http2_client.rs",
        include_str!("../../trioxide_host/src/http2_client.rs"),
    ),
    (
        "http2_files.rs",
        include_str!("../../trioxide_host/src/http2_files.rs"),
    ),
    (
        "http2_secure.rs",
        include_str!("../../trioxide_host/src/http2_secure.rs"),
    ),
    ("lib.rs", include_str!("../../trioxide_host/src/lib.rs")),
    (
        "mailbox.rs",
        include_str!("../../trioxide_host/src/mailbox.rs"),
    ),
    (
        "messaging.rs",
        include_str!("../../trioxide_host/src/messaging.rs"),
    ),
    ("os.rs", include_str!("../../trioxide_host/src/os.rs")),
    (
        "os/unix.rs",
        include_str!("../../trioxide_host/src/os/unix.rs"),
    ),
    (
        "os/windows.rs",
        include_str!("../../trioxide_host/src/os/windows.rs"),
    ),
    (
        "performance.rs",
        include_str!("../../trioxide_host/src/performance.rs"),
    ),
    (
        "primes.rs",
        include_str!("../../trioxide_host/src/primes.rs"),
    ),
    (
        "process.rs",
        include_str!("../../trioxide_host/src/process.rs"),
    ),
    (
        "reactor.rs",
        include_str!("../../trioxide_host/src/reactor.rs"),
    ),
    (
        "sqlite.rs",
        include_str!("../../trioxide_host/src/sqlite.rs"),
    ),
    (
        "sqlite/functions.rs",
        include_str!("../../trioxide_host/src/sqlite/functions.rs"),
    ),
    (
        "handles.rs",
        include_str!("../../trioxide_host/src/handles.rs"),
    ),
    ("net.rs", include_str!("../../trioxide_host/src/net.rs")),
    (
        "net/connect.rs",
        include_str!("../../trioxide_host/src/net/connect.rs"),
    ),
    (
        "net/servers.rs",
        include_str!("../../trioxide_host/src/net/servers.rs"),
    ),
    (
        "net/socket.rs",
        include_str!("../../trioxide_host/src/net/socket.rs"),
    ),
    (
        "net/state.rs",
        include_str!("../../trioxide_host/src/net/state.rs"),
    ),
    ("tcp.rs", include_str!("../../trioxide_host/src/tcp.rs")),
    (
        "tcp/connection.rs",
        include_str!("../../trioxide_host/src/tcp/connection.rs"),
    ),
    (
        "tcp/descriptor.rs",
        include_str!("../../trioxide_host/src/tcp/descriptor.rs"),
    ),
    (
        "tcp/large_pages.rs",
        include_str!("../../trioxide_host/src/tcp/large_pages.rs"),
    ),
    (
        "tcp/no_passing.rs",
        include_str!("../../trioxide_host/src/tcp/no_passing.rs"),
    ),
    (
        "tcp/passing.rs",
        include_str!("../../trioxide_host/src/tcp/passing.rs"),
    ),
    (
        "tcp/shared.rs",
        include_str!("../../trioxide_host/src/tcp/shared.rs"),
    ),
    ("roots.rs", include_str!("../../trioxide_host/src/roots.rs")),
    ("tls.rs", include_str!("../../trioxide_host/src/tls.rs")),
    (
        "tls/certificates.rs",
        include_str!("../../trioxide_host/src/tls/certificates.rs"),
    ),
    (
        "tls/passphrase.rs",
        include_str!("../../trioxide_host/src/tls/passphrase.rs"),
    ),
    (
        "tls/pfx.rs",
        include_str!("../../trioxide_host/src/tls/pfx.rs"),
    ),
    (
        "tls/connect.rs",
        include_str!("../../trioxide_host/src/tls/connect.rs"),
    ),
    (
        "tls/exports.rs",
        include_str!("../../trioxide_host/src/tls/exports.rs"),
    ),
    (
        "tls/listener.rs",
        include_str!("../../trioxide_host/src/tls/listener.rs"),
    ),
    (
        "tls/options.rs",
        include_str!("../../trioxide_host/src/tls/options.rs"),
    ),
    (
        "tls/socket.rs",
        include_str!("../../trioxide_host/src/tls/socket.rs"),
    ),
    (
        "tls/server.rs",
        include_str!("../../trioxide_host/src/tls/server.rs"),
    ),
    (
        "tls/sessions.rs",
        include_str!("../../trioxide_host/src/tls/sessions.rs"),
    ),
    ("url.rs", include_str!("../../trioxide_host/src/url.rs")),
    (
        "url/ordinary.rs",
        include_str!("../../trioxide_host/src/url/ordinary.rs"),
    ),
    (
        "url/params.rs",
        include_str!("../../trioxide_host/src/url/params.rs"),
    ),
    (
        "url/site.rs",
        include_str!("../../trioxide_host/src/url/site.rs"),
    ),
    ("tty.rs", include_str!("../../trioxide_host/src/tty.rs")),
    ("udp.rs", include_str!("../../trioxide_host/src/udp.rs")),
    ("usage.rs", include_str!("../../trioxide_host/src/usage.rs")),
    ("util.rs", include_str!("../../trioxide_host/src/util.rs")),
];

const WORKSPACE_MANIFEST: &str = r#"# Generated by trioxide. Do not edit.
[workspace]
resolver = "3"
# The path dependencies are members too.
members = ["app"]

[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
panic = "abort"
strip = true
"#;

/// Programs go by the kinds of values all the time, each time in another place. Processors predict
/// a few comparisons better than a jump through a table.
const CARGO_CONFIG: &str = r#"# Generated by trioxide. Do not edit.
[build]
rustflags = ["-C", "jump-tables=no"]
"#;

/// Where to build, and what with.
#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// The cargo workspace to write and build in.
    pub staging_dir: PathBuf,
    /// The `trioxide_rt` crate, which the numeric functions depend on.
    pub island_runtime: PathBuf,
    /// A shell command that runs the program, whose path is in `TRIOXIDE_PROGRAM`, the way it
    /// will be used. The program is then built twice, the second time for what ran.
    pub training: Option<String>,
}

/// Writes `program` as a cargo workspace into `options.staging_dir`, builds it and copies the
/// binary to `out`.
pub fn build(
    program: &NativeProgram,
    options: &BuildOptions,
    out: &Path,
) -> Result<(), BuildError> {
    let staging = &options.staging_dir;
    let _lock = workspace::lock(staging)?;
    write(&staging.join("Cargo.toml"), WORKSPACE_MANIFEST)?;
    write(&staging.join(".cargo/config.toml"), CARGO_CONFIG)?;
    let layout = Layout {
        crates: staging,
        program: &staging.join("app"),
        root: "main.rs",
        manifest: &format!("{}\n[dependencies]\n", package_table("app")),
        path_to_crates: "../",
        island_runtime: &options.island_runtime,
    };
    stage(program, &layout)?;
    let flags = match &options.training {
        Some(command) => training::train(staging, command)?,
        None => Vec::new(),
    };
    let target = staging.join("target");
    workspace::cargo(
        staging,
        &target,
        &flags,
        &["build", "--release", "-p", "app"],
    )?;
    let binary = binary(&target);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io(parent, &e))?;
    }
    // A running copy can't be overwritten, but it can be replaced.
    let _ = std::fs::remove_file(out);
    std::fs::copy(&binary, out).map_err(|e| io(out, &e))?;
    Ok(())
}

/// The binary that cargo wrote to a target directory.
pub(crate) fn binary(target: &Path) -> PathBuf {
    target
        .join("release")
        .join(format!("app{}", std::env::consts::EXE_SUFFIX))
}

/// Where the crates of a program go.
pub(crate) struct Layout<'l> {
    /// The directory of the runtime's crates, and of those that a large program is split into.
    pub crates: &'l Path,
    /// The directory of the program's own crate.
    pub program: &'l Path,
    /// The file name of its root.
    pub root: &'l str,
    /// Its manifest up to its dependencies on generated crates and the runtime.
    pub manifest: &'l str,
    /// `crates` as it is seen from `program`, with a slash.
    pub path_to_crates: &'l str,
    /// The `trioxide_rt` crate.
    pub island_runtime: &'l Path,
}

/// Writes a program's crates.
pub(crate) fn stage(program: &NativeProgram, layout: &Layout<'_>) -> Result<(), BuildError> {
    let staging = layout.crates;
    let (name, manifest, sources) = match program.runtime {
        Runtime::Node => ("trioxide_node", NODE_MANIFEST, NODE_SOURCES),
        Runtime::Ecma => ("trioxide_ecma", ECMA_MANIFEST, ECMA_SOURCES),
    };
    let runtime = staging.join(name);
    let manifest = runtime_manifest(name, manifest).replace(
        "trioxide_rt = { workspace = true,",
        &format!(
            "trioxide_rt = {{ path = {:?},",
            layout.island_runtime.display().to_string()
        ),
    );
    write(&runtime.join("Cargo.toml"), &manifest)?;
    for (path, source) in sources {
        write(&runtime.join("src").join(path), source)?;
    }
    for (feature, path, contents) in ECMA_DATA {
        if program.features.contains(feature) {
            write(&runtime.join("data").join(path), contents)?;
        }
    }
    let mut dependencies =
        workspace::write_islands(staging, &program.islands, layout.island_runtime)?;
    if !program.host.is_empty() {
        let host = staging.join("trioxide_host");
        let manifest = runtime_manifest("trioxide_host", HOST_MANIFEST).replace(
            "trioxide_ecma.workspace = true",
            "trioxide_ecma = { path = \"../trioxide_ecma\", default-features = false }",
        );
        write(&host.join("Cargo.toml"), &manifest)?;
        for (path, source) in HOST_SOURCES {
            write(&host.join("src").join(path), source)?;
        }
        let _ = writeln!(
            dependencies,
            "trioxide_host = {{ path = \"../trioxide_host\", default-features = false, features = {:?} }}",
            program.host
        );
    }
    // What every crate of the program depends on.
    let runtime = format!(
        "{name} = {{ path = \"../{name}\", default-features = false, features = {:?} }}\n{dependencies}",
        program.features
    );
    let split = parts::split(&program.main, &program.modules);
    let (parts, main) = match &split {
        Some((parts, main)) => (parts.as_slice(), main),
        None => (&[][..], &program.main),
    };
    remove_stale_parts(staging, parts)?;
    let mut dependencies = runtime.clone();
    for part in parts {
        let modules: Vec<_> = part
            .modules
            .iter()
            .map(|index| &program.modules[*index])
            .collect();
        let others = path_dependencies(part.dependencies.iter());
        let manifest = format!("{runtime}{others}");
        write_crate(
            &staging.join(&part.name),
            &format!("{}\n[dependencies]\n{manifest}", package_table(&part.name)),
            ("lib.rs", &part.root),
            &modules,
        )?;
    }
    dependencies.push_str(&path_dependencies(parts.iter().map(|part| &part.name)));
    let modules: Vec<_> = if split.is_none() {
        program.modules.iter().collect()
    } else {
        Vec::new()
    };
    let dependencies = dependencies.replace("\"../", &format!("\"{}", layout.path_to_crates));
    write_crate(
        layout.program,
        &format!("{}{dependencies}", layout.manifest),
        (layout.root, main),
        &modules,
    )
}

/// Dependencies on crates of the program.
fn path_dependencies<'n>(names: impl Iterator<Item = &'n String>) -> String {
    let mut dependencies = String::new();
    for name in names {
        let _ = writeln!(dependencies, "{name} = {{ path = \"../{name}\" }}");
    }
    dependencies
}

/// Writes a crate with a program's modules in `dir`. `root` is its root's name and code.
fn write_crate(
    dir: &Path,
    manifest: &str,
    root: (&str, &String),
    modules: &[&(String, String)],
) -> Result<(), BuildError> {
    let source_dir = dir.join("src");
    remove_stale(&source_dir, root.0, modules)?;
    write(&dir.join("Cargo.toml"), manifest)?;
    for (path, source) in modules {
        write(&source_dir.join(path), source)?;
    }
    write(&source_dir.join(root.0), root.1)
}

/// Removes the crates of another program that this one doesn't have.
fn remove_stale_parts(staging: &Path, parts: &[parts::Part]) -> Result<(), BuildError> {
    let entries = std::fs::read_dir(staging).map_err(|e| io(staging, &e))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_part = name.to_str().is_some_and(|name| name.starts_with("app_"));
        if is_part && !parts.iter().any(|part| *part.name == *name) {
            std::fs::remove_dir_all(entry.path()).map_err(|e| io(&entry.path(), &e))?;
        }
    }
    Ok(())
}

/// Removes another program's modules.
fn remove_stale(dir: &Path, root: &str, modules: &[&(String, String)]) -> Result<(), BuildError> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name != root && !modules.iter().any(|(path, _)| **path == *name) {
            std::fs::remove_file(entry.path()).map_err(|e| io(&entry.path(), &e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().into_string().unwrap());
            if entry.path().is_dir() {
                files(&entry.path(), &format!("{name}/"), out);
            } else {
                out.push(name);
            }
        }
    }

    #[test]
    fn every_runtime_source_is_embedded() {
        for (name, sources) in [
            ("trioxide_node", NODE_SOURCES),
            ("trioxide_ecma", ECMA_SOURCES),
            ("trioxide_host", HOST_SOURCES),
        ] {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join(name)
                .join("src");
            let mut expected = Vec::new();
            files(&dir, "", &mut expected);
            expected.sort();
            let mut embedded: Vec<&str> = sources.iter().map(|(name, _)| *name).collect();
            embedded.sort_unstable();
            assert_eq!(expected, embedded);
        }
    }
}
