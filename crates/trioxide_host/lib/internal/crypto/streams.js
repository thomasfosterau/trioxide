// Hash, Hmac and the ciphers are streams in programs that use them so.

import { provide } from 'internal/optional';
import { Transform, Writable } from 'stream';

provide('Transform', Transform);
provide('Writable', Writable);
