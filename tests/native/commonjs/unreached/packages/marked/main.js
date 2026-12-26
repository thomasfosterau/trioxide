// Nothing says that this package has no side effects.
import './first.js';
import { unused } from './second.js';
const kept = (globalThis.marks ??= []).push('main.js ran');
const used = () => 'renamed';
export { used as renamed, unused, kept };
