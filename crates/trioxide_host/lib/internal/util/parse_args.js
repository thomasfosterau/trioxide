// `util.parseArgs`.

import {
  checkBoolean,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';

const own = (object, name) => (Object.hasOwn(object, name) ? object[name] : undefined);
const invalidValue = (message) => codedError(TypeError, 'ERR_PARSE_ARGS_INVALID_OPTION_VALUE', message);

function checkList(value, name, check) {
  if (!Array.isArray(value)) throw invalidArgumentType(name, 'an instance of Array', value);
  if (check) value.forEach((item, index) => check(item, `${name}[${index}]`));
}

function checkOption(name, option) {
  checkObject(option, `options.${name}`);
  const type = own(option, 'type');
  if (type !== 'string' && type !== 'boolean') {
    throw invalidArgumentType(`options.${name}.type`, "('string|boolean')", type);
  }
  if (Object.hasOwn(option, 'short')) {
    checkString(option.short, `options.${name}.short`);
    if (option.short.length !== 1) {
      throw invalidArgumentValue(`options.${name}.short`, option.short, 'must be a single character');
    }
  }
  const multiple = own(option, 'multiple');
  if (Object.hasOwn(option, 'multiple')) checkBoolean(multiple, `options.${name}.multiple`);
  const initial = own(option, 'default');
  if (initial === undefined) return;
  const check = type === 'string' ? checkString : checkBoolean;
  if (multiple) checkList(initial, `options.${name}.default`, check);
  else check(initial, `options.${name}.default`);
}

/** Splits the arguments into options, positionals and the `--` that ends the options. */
class Parser {
  #options;
  #rest;
  #index = -1;
  /** How many of the next arguments were one, such as `-abc`. */
  #grouped = 0;
  tokens = [];

  constructor(args, options) {
    this.#rest = [...args];
    this.#options = options;
    while (this.#rest.length > 0) this.#next();
  }

  #typeOf(name) {
    return own(own(this.#options, name) ?? {}, 'type');
  }

  #nameOf(short) {
    const found = Object.entries(this.#options).find(([, option]) => own(option, 'short') === short);
    return found?.[0] ?? short;
  }

  #next() {
    const argument = this.#rest.shift();
    if (this.#grouped > 0) this.#grouped -= 1;
    else this.#index += 1;
    if (argument === '--') {
      this.tokens.push({ kind: 'option-terminator', index: this.#index });
      for (const value of this.#rest.splice(0)) {
        this.#index += 1;
        this.tokens.push({ kind: 'positional', index: this.#index, value });
      }
    } else if (argument.length > 2 && argument.startsWith('--')) {
      const at = argument.indexOf('=', 3);
      if (at === -1) this.#option(argument.slice(2), argument);
      else this.#option(argument.slice(2, at), argument.slice(0, at), argument.slice(at + 1));
    } else if (argument.length > 1 && argument.startsWith('-')) {
      this.#short(argument);
    } else {
      this.tokens.push({ kind: 'positional', index: this.#index, value: argument });
    }
  }

  #short(argument) {
    const name = this.#nameOf(argument[1]);
    if (argument.length === 2) {
      this.#option(name, argument);
    } else if (this.#typeOf(name) === 'string') {
      this.#option(name, argument.slice(0, 2), argument.slice(2));
    } else {
      const parts = [];
      for (let index = 1; index < argument.length; index += 1) {
        if (this.#typeOf(this.#nameOf(argument[index])) === 'string') {
          // The rest is its value.
          parts.push(`-${argument.slice(index)}`);
          break;
        }
        parts.push(`-${argument[index]}`);
      }
      this.#rest.unshift(...parts);
      this.#grouped = parts.length;
    }
  }

  #option(name, rawName, inline) {
    let value = inline;
    let inlineValue = inline === undefined ? undefined : true;
    const index = this.#index;
    if (inline === undefined && this.#typeOf(name) === 'string' && this.#rest.length > 0) {
      value = this.#rest.shift();
      inlineValue = false;
      this.#index += 1;
    }
    this.tokens.push({ kind: 'option', name, rawName, index, value, inlineValue });
  }
}

function checkUsage({ options, allowPositionals, allowNegative }, token) {
  let { name } = token;
  const { rawName, value, inlineValue } = token;
  if (!Object.hasOwn(options, name)) {
    const positive = name.startsWith('no-') ? name.slice(3) : undefined;
    const isNegated =
      allowNegative && Object.hasOwn(options, positive) && own(options[positive], 'type') === 'boolean';
    if (!isNegated) {
      const hint = allowPositionals
        ? `. To specify a positional argument starting with a '-', place it at the end of the command after '--', as in '-- "${rawName}"`
        : '';
      throw codedError(TypeError, 'ERR_PARSE_ARGS_UNKNOWN_OPTION', `Unknown option '${rawName}'${hint}`);
    }
    name = positive;
  }
  const short = own(options[name], 'short');
  const type = own(options[name], 'type');
  const shown = `${short ? `-${short}, ` : ''}--${name}`;
  if (type === 'string' && typeof value !== 'string') {
    throw invalidValue(`Option '${shown} <value>' argument missing`);
  }
  if (type === 'boolean' && value != null) throw invalidValue(`Option '${shown}' does not take an argument`);
  if (!inlineValue && value?.length > 1 && value.startsWith('-')) {
    const example = rawName.startsWith('--') ? `'${rawName}=-XYZ'` : `'--${token.name}=-XYZ' or '${rawName}-XYZ'`;
    throw invalidValue(
      `Option '${rawName}' argument is ambiguous.\n` +
        `Did you forget to specify the option argument for '${rawName}'?\n` +
        `To specify an option argument starting with a dash use ${example}.`,
    );
  }
}

function store(token, { options, allowNegative }, values) {
  if (token.name === '__proto__') return;
  let { value } = token;
  if (allowNegative && token.name.startsWith('no-') && value === undefined) {
    token.name = token.name.slice(3);
    value = false;
  }
  const { name } = token;
  if (own(own(options, name) ?? {}, 'multiple')) (values[name] ??= []).push(value ?? true);
  else values[name] = value ?? true;
}

export function parseArgs(config = {}) {
  const strict = own(config, 'strict') ?? true;
  const settings = {
    args: own(config, 'args') ?? process.argv.slice(2),
    strict,
    allowPositionals: own(config, 'allowPositionals') ?? !strict,
    tokens: own(config, 'tokens') ?? false,
    allowNegative: own(config, 'allowNegative') ?? false,
    options: own(config, 'options') ?? { __proto__: null },
  };
  checkList(settings.args, 'args');
  for (const name of ['strict', 'allowPositionals', 'tokens', 'allowNegative']) checkBoolean(settings[name], name);
  const { options } = settings;
  checkObject(options, 'options');
  for (const [name, option] of Object.entries(options)) checkOption(name, option);

  const { tokens } = new Parser(settings.args, options);
  const result = { values: { __proto__: null }, positionals: [] };
  if (settings.tokens) result.tokens = tokens;
  for (const token of tokens) {
    if (token.kind === 'option') {
      if (strict) checkUsage(settings, token);
      store(token, settings, result.values);
    } else if (token.kind === 'positional') {
      if (!settings.allowPositionals) {
        throw codedError(
          TypeError,
          'ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL',
          `Unexpected argument '${token.value}'. This command does not take positional arguments`,
        );
      }
      result.positionals.push(token.value);
    }
  }
  for (const [name, option] of Object.entries(options)) {
    const initial = own(option, 'default');
    if (initial !== undefined && result.values[name] === undefined && name !== '__proto__') {
      result.values[name] = initial;
    }
  }
  return result;
}

provide('parseArgs', parseArgs);
