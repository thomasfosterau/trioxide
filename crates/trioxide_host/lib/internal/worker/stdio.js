// `worker.stdout` and `worker.stderr`.

import { provide } from 'internal/optional';
import { Readable } from 'stream';

/** A stream of what the worker writes, which goes on to the program's own unless it's asked for. */
provide('worker/stdio', () => new Readable({ read() {} }));
