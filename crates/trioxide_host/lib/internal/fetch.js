// The classes of fetch, which are globals. fetch itself is one of `internal/fetch/fetch`.

import { FormData } from 'internal/fetch/formdata';
import { Headers } from 'internal/fetch/headers';
import { Request } from 'internal/fetch/request';
import { Response } from 'internal/fetch/response';
import { defineGlobals } from 'internal/streams/common';

defineGlobals({ FormData, Headers, Request, Response });
