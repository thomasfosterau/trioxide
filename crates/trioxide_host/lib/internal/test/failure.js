// What fails a test.

import { codedError } from 'internal/errors';
import { inspect } from 'util';

export const CANCELLED_BY_PARENT = 'cancelledByParent';
export const ABORTED = 'testAborted';
export const SUBTESTS_FAILED = 'subtestsFailed';
export const CODE_FAILURE = 'testCodeFailure';
export const TIMEOUT_FAILURE = 'testTimeoutFailure';
export const HOOK_FAILURE = 'hookFailed';

/** The failures that are about an error of the program's, which the reporters show instead. */
export const FROM_PROGRAM = new Set([CODE_FAILURE, HOOK_FAILURE, 'uncaughtException', 'unhandledRejection']);

const failures = new WeakSet();

/** `ERR_TEST_FAILURE`, for an error or for a reason in words. */
export function testFailure(error, failureType) {
  let message = error?.message ?? error;
  if (typeof message !== 'string') message = inspect(message);
  const failure = codedError(Error, 'ERR_TEST_FAILURE', message);
  failure.failureType = failureType;
  failure.cause = error;
  failures.add(failure);
  return failure;
}

export const isTestFailure = (error) => typeof error === 'object' && failures.has(error);
