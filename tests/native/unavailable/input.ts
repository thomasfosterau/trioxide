// Compiled for the "web" environment, which has neither these globals nor Node's modules.
export const bytes = Buffer.from("text");
export const mode = process.env.MODE;
export const again = process.pid;

// Looking for a global first is how a program supports both.
export const next = typeof setImmediate === "function" ? setImmediate : setTimeout;
