# Test262

[Test262](https://github.com/tc39/test262) is ECMA-262's own test suite. `trioxide_test262` compiles
its tests with `trioxide native` and runs them, and compares how they end with the failures that are
recorded here.

```sh
cargo run --release -p trioxide_test262 -- run built-ins/Array/prototype/flat
cargo run --release -p trioxide_test262 -- run --every 100   # what CI runs for a pull request
cargo run --release -p trioxide_test262 -- run --update language/statements/for-of
```

It fetches the suite the first time, into `target/test262`. The whole suite is about 104,000 runs,
most tests being run as sloppy and as strict code, and takes about 25 hours of a processor core. The
`Test262` workflow runs it daily in parts, and by hand for a branch that changes the suite's setup.
To record what it found, download its `test262-results` artifact and run

```sh
cargo run --release -p trioxide_test262 -- report --update results.tsv
```

| | |
|---|---|
| `REVISION` | the commit of Test262 |
| `unimplemented.txt` | features that trioxide lacks entirely; their tests are counted but not tried |
| `failures/` | the tests that fail, by directory, with why |

A test that fails and isn't in `failures/` makes the run fail. One that passes and is there is only
reported, so that a fix doesn't need the whole suite; `--update` takes it out.

## Why a test fails

| | |
|---|---|
| `unsupported` | trioxide says it can't compile the program, as with source phase imports; or the runner lacks `trioxide_host` |
| `rejected` | trioxide says a correct program is wrong |
| `accepted` | trioxide compiles what should be a syntax error |
| `panic` | trioxide panics |
| `rust` | `rustc` rejects the Rust that trioxide wrote |
| `wrong` | the program throws, or doesn't throw what it should |
| `crash`, `timeout` | the program crashes, or runs for more than 20 seconds |

`panic`, `rust` and `crash` are always bugs of trioxide.

## How tests are run

- Every test is a program of its own: what one does to the built-ins changes how trioxide compiles
  the rest of the program.
- The runtime is optimised, and built once as a shared library. The programs aren't optimised by
  `rustc`, but do go through trioxide's own passes and analyses.
- A test in strict code becomes a module if that means the same, and any other is compiled as a
  script, which no file of a program is otherwise: its `var`s and functions are properties of the
  global object. `let`s, `const`s and classes are only seen by the code of the test itself.
- A test passes once its code has run to the end, or has called `$DONE` if it is `async`. A promise
  that is rejected without a handler ends a program in Node, but Test262 doesn't mind.
- `$262` is in `crates/trioxide_test262/runtime/host.rs`, which is part of the shared library. It has
  `global`, `createRealm`, `detachArrayBuffer`, `evalScript` and `gc`. Its other functions throw: they
  need threads.
- Where the harness makes functions from strings for tests of something else, that is replaced
  (`REPLACED` in `crates/trioxide_test262/src/program.rs`).
- A test that must be rejected early passes if trioxide's parser rejects it as it is, or if trioxide
  finds an error in the program.

## Results

The first full run, on 2026-12-26: 81,857 of 103,970 runs pass (78.7%), or 90.5% of those tried,
since the 13,562 for Temporal aren't. The workflow's summary has the table by directory.
