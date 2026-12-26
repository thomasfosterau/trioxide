// This can't be compiled.
export const evaluate = (code) => eval(code);
export const load = (code) => WebAssembly.compile(code);
