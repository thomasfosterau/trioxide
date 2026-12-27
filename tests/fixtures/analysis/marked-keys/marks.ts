// Native programs don't have these functions, as the compiler takes out the calls. The analysis
// knows them too, so they are no functions of the program here.
const second = new Function("_", "value", "return value");
Object.assign(globalThis, { trioxide$writes: second, trioxide$declared: second });
