// Nothing imports from here, so that the classes of the other module are only known as values.
const handlers = globalThis as unknown as Record<string, (reason: any) => string>;

handlers.describeReason = (reason) => reason.describe();
handlers.retitleReason = (reason) => {
  reason.title = 'changed';
  return reason.title;
};
