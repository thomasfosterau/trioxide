// The functions aren't there in native programs, where the compiler takes out the calls.
Object.assign(globalThis, {
  trioxide$writes: (_what: string, key: unknown) => key,
  trioxide$declared: (_type: string, value: unknown) => value,
});
