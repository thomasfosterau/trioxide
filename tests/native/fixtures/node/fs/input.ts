// node:fs: the functions that wait, on every kind of file and with what can go wrong.

import fs from 'node:fs';
import { constants, readFileSync, writeFileSync } from 'fs';
import { join } from 'node:path';

const root = fs.realpathSync(fs.mkdtempSync('/tmp/trioxide-fs-'));
const at = (path: string) => join(root, path);
const clean = <T>(value: T) =>
  typeof value === 'string' ? value.replaceAll(root, '<root>') : value;

/** Prints what a call returns, or its error with all it says. */
function attempt(name: string, act: () => unknown) {
  try {
    console.log(name, clean(act()));
  } catch (error) {
    const { message, ...rest } = error as Error & Record<string, unknown>;
    const own = Object.entries(rest).filter(([key]) => key !== 'info');
    console.log(name, (error as Error).name, clean(message));
    console.log('  ', ...own.map(([key, value]) => `${key}=${clean(value)}`));
  }
}

function contents() {
  const file = at('a.txt');
  writeFileSync(file, 'héllo\n');
  console.log(readFileSync(file, 'utf8'), readFileSync(file), readFileSync(file, { encoding: 'hex' }));
  fs.appendFileSync(file, Buffer.from('more'));
  fs.appendFileSync(file, new DataView(new Uint8Array([33, 10]).buffer));
  console.log(readFileSync(file, 'latin1'), readFileSync(new URL(`file://${file}`), 'utf8'));
  console.log(readFileSync(Buffer.from(file), 'base64'), readFileSync('/dev/null').length);
  const truncated = at('truncated');
  writeFileSync(truncated, 'abcdef', { flag: 'wx', mode: 0o640 });
  fs.truncateSync(truncated, 2);
  console.log(readFileSync(truncated, 'utf8'), (fs.statSync(truncated).mode & 0o777).toString(8));
  attempt('missing', () => readFileSync(at('nope')));
  attempt('directory', () => readFileSync(root));
  attempt('to a directory', () => writeFileSync(root, ''));
  attempt('exclusive', () => writeFileSync(truncated, '', { flag: 'ax' }));
}

function arguments_() {
  attempt('null byte', () => readFileSync('a\0b'));
  attempt('path', () => readFileSync(null as never));
  attempt('url', () => readFileSync(new URL('http://example.com/a')));
  attempt('encoding', () => readFileSync('a', 'zz' as never));
  attempt('options', () => readFileSync('a', 5 as never));
  attempt('data', () => writeFileSync('a', 5 as never));
  attempt('flags', () => fs.openSync('a', 'zz'));
  attempt('mode', () => fs.chmodSync('a', '9'));
  attempt('mode', () => fs.chmodSync('a', 1.5));
  attempt('time', () => fs.utimesSync('a', {} as never, 1));
  attempt('owner', () => fs.chownSync('a', -5, 1));
  attempt('recursive', () => fs.mkdirSync('a', { recursive: 1 as never }));
  attempt('prefix', () => fs.mkdtempSync(5 as never));
  attempt('link', () => fs.symlinkSync('a', 'b', 'zz' as never));
  attempt('access', () => fs.accessSync('a', 9));
  attempt('descriptor', () => fs.closeSync(-1));
  attempt('descriptor', () => fs.fstatSync('1' as never));
  attempt('offset', () => fs.readSync(0, Buffer.alloc(4), -1, 2, 0));
  attempt('length', () => fs.readSync(0, Buffer.alloc(4), 0, 9, 0));
  attempt('empty', () => fs.readSync(0, Buffer.alloc(0), 0, 4, 0));
  attempt('position', () => fs.readSync(0, Buffer.alloc(4), 0, 1, 'x' as never));
  attempt('buffers', () => fs.readvSync(0, 'x' as never));
  attempt('offset', () => fs.writeSync(1, Buffer.alloc(3), 5));
  attempt('copy', () => fs.cpSync('a', 'b', { force: 1 as never }));
  console.log(fs.existsSync(5 as never), fs.existsSync('a\0'));
}

function directories() {
  attempt('mkdir', () => fs.mkdirSync(at('x/y/z'), { recursive: true }));
  attempt('mkdir', () => fs.mkdirSync(at('x/y/z'), { recursive: true }));
  attempt('mkdir', () => fs.mkdirSync(at('x')));
  attempt('mkdir', () => fs.mkdirSync(at('no/x')));
  attempt('mkdir', () => fs.mkdirSync(at('a.txt'), { recursive: true }));
  attempt('mkdir', () => fs.mkdirSync(at('a.txt/q/r'), { recursive: true }));
  fs.symlinkSync('a.txt', at('link'));
  fs.symlinkSync('nowhere', at('broken'));
  fs.symlinkSync('x', at('dirlink'));
  writeFileSync(at('x/one'), '1');
  writeFileSync(at('x/y/two'), '22');
  console.log(fs.readdirSync(root), fs.readdirSync(at('x'), 'buffer'));
  console.log(fs.readdirSync(root, { recursive: true }));
  for (const recursive of [false, true]) {
    for (const entry of fs.readdirSync(root, { withFileTypes: true, recursive })) {
      const kinds = [entry.isFile(), entry.isDirectory(), entry.isSymbolicLink(), entry.isFIFO()];
      console.log(entry.name, clean(entry.parentPath), ...kinds);
    }
  }
  attempt('readdir', () => fs.readdirSync(at('nope')));
  attempt('readdir', () => fs.readdirSync(at('a.txt')));
  const directory = fs.opendirSync(at('x'));
  const names: string[] = [];
  for (let entry = directory.readSync(); entry; entry = directory.readSync()) names.push(entry.name);
  directory.closeSync();
  console.log(names.sort(), clean(directory.path), directory instanceof fs.Dir);
  attempt('closed', () => directory.readSync());
}

function links() {
  attempt('readlink', () => fs.readlinkSync(at('link')));
  attempt('readlink', () => fs.readlinkSync(at('a.txt')));
  attempt('realpath', () => fs.realpathSync(at('x/../link')));
  attempt('realpath', () => fs.realpathSync.native(at('dirlink/y')));
  attempt('realpath', () => fs.realpathSync(at('broken')));
  attempt('realpath', () => fs.realpathSync.native(at('broken')));
  attempt('realpath', () => fs.realpathSync(at('dirlink/nope/b')));
  attempt('link', () => fs.linkSync(at('a.txt'), at('hard')));
  attempt('link', () => fs.linkSync(at('nope'), at('hard2')));
  attempt('symlink', () => fs.symlinkSync('a.txt', at('link')));
}

function metadata() {
  const file = at('a.txt');
  const stats = fs.statSync(file);
  console.log(stats.size, stats.nlink, stats.mode.toString(8), Object.keys(stats));
  console.log(stats.isFile(), stats.isDirectory(), stats.isSocket(), stats instanceof fs.Stats);
  const exact = fs.statSync(file, { bigint: true });
  console.log(exact.size, exact.isFile(), Object.keys(exact));
  console.log(exact.mtimeMs === exact.mtimeNs / 1_000_000n, Number(exact.ino) === stats.ino);
  console.log(fs.lstatSync(at('link')).isSymbolicLink(), fs.statSync(at('link')).isFile());
  console.log(fs.statSync(at('nope'), { throwIfNoEntry: false }));
  attempt('stat', () => fs.statSync(at('a.txt/b'), { throwIfNoEntry: false }));
  attempt('lstat', () => fs.lstatSync(at('a.txt/b'), { throwIfNoEntry: false }));
  attempt('stat', () => fs.statSync(at('nope')));
  attempt('lstat', () => fs.lstatSync(at('nope')));
  fs.utimesSync(file, 1.2345678901, 1700000000.123999);
  const { atimeNs, mtimeNs, mtime } = fs.statSync(file, { bigint: true });
  console.log(atimeNs, mtimeNs, mtime);
  fs.utimesSync(file, new Date(-1500), '10000000000');
  const changed = fs.statSync(file);
  console.log(changed.atimeMs, changed.mtimeMs, changed.atime);
  fs.lutimesSync(at('link'), 5, 6);
  console.log(fs.lstatSync(at('link')).mtimeMs, fs.statSync(at('link')).mtimeMs);
  fs.chmodSync(file, '600');
  console.log((fs.statSync(file).mode & 0o777).toString(8));
  fs.chownSync(file, stats.uid, stats.gid);
  const { bsize, type } = fs.statfsSync(root);
  console.log(typeof bsize, typeof type, typeof fs.statfsSync(root, { bigint: true }).blocks);
  attempt('statfs', () => fs.statfsSync(at('nope')));
  attempt('access', () => fs.accessSync(file, constants.R_OK | constants.W_OK));
  attempt('access', () => fs.accessSync(at('nope')));
}

function descriptors() {
  const fd = fs.openSync(at('fd'), 'w+');
  console.log(fs.writeSync(fd, 'hello world'), fs.writeSync(fd, Buffer.from('HE'), 0, 2, 0));
  console.log(fs.writeSync(fd, '!!', 5), fs.writeSync(fd, 'ff00', null, 'hex'));
  const buffer = Buffer.alloc(8);
  console.log(fs.readSync(fd, buffer, 0, 8, 0), buffer.toString());
  console.log(fs.readSync(fd, buffer, { position: 6n }), buffer);
  console.log(fs.readSync(fd, buffer), fs.readSync(fd, buffer, 0, 0, null));
  console.log(fs.readvSync(fd, [Buffer.alloc(2), buffer], 1), buffer.toString());
  console.log(fs.writevSync(fd, [Buffer.from('ab'), new Uint16Array([0x6463])]));
  console.log(fs.fstatSync(fd).size, fs.writevSync(fd, []));
  fs.ftruncateSync(fd, 3);
  fs.futimesSync(fd, 1, 2);
  fs.fchmodSync(fd, 0o600);
  fs.fsyncSync(fd);
  fs.fdatasyncSync(fd);
  console.log(fs.fstatSync(fd).mtimeMs, readFileSync(fd, 'utf8'));
  fs.closeSync(fd);
  console.log(readFileSync(at('fd'), 'utf8'));
  attempt('close', () => fs.closeSync(fd));
  attempt('read', () => fs.readSync(9999, buffer));
  attempt('write', () => writeFileSync(9999, 'a'));
  attempt('readFile', () => readFileSync(9999));
  attempt('ftruncate', () => fs.ftruncateSync(9999));
  attempt('open', () => fs.openSync(at('no/no'), 'r'));
  attempt('open', () => fs.openSync(at('a.txt'), 'wx'));
  fs.writeFileSync(1, 'after what console has written\n');
  fs.writeSync(1, 'and before\n');
}

function changes() {
  const file = at('a.txt');
  fs.copyFileSync(file, at('copy'));
  console.log(fs.statSync(at('copy')).mode === fs.statSync(file).mode);
  fs.copyFileSync(file, file);
  console.log(readFileSync(file, 'utf8'));
  attempt('copy', () => fs.copyFileSync(file, at('copy'), constants.COPYFILE_EXCL));
  attempt('copy', () => fs.copyFileSync(at('x'), at('copy2')));
  attempt('copy', () => fs.copyFileSync(file, at('x')));
  attempt('copy', () => fs.copyFileSync(at('nope'), at('copy2')));
  fs.renameSync(at('copy'), at('moved'));
  console.log(fs.existsSync(at('copy')), fs.existsSync(at('moved')));
  attempt('rename', () => fs.renameSync(at('nope'), at('b')));
  fs.cpSync(at('x'), at('all/of/x'), { recursive: true });
  console.log(fs.readdirSync(at('all'), { recursive: true }));
  attempt('unlink', () => fs.unlinkSync(at('nope')));
  attempt('rmdir', () => fs.rmdirSync(at('x')));
  attempt('rmdir', () => fs.rmdirSync(at('x/y/z')));
  attempt('rm', () => fs.rmSync(at('x')));
  attempt('rm', () => fs.rmSync(at('nope')));
  attempt('rm', () => fs.rmSync(at('nope'), { force: true }));
  attempt('rm', () => fs.rmSync(at('dirlink')));
  attempt('rm', () => fs.rmSync(at('x'), { recursive: true }));
}

export function main() {
  try {
    for (const part of [contents, arguments_, directories, links, metadata, descriptors, changes]) {
      console.log(`# ${part.name}`);
      part();
    }
    console.log(constants);
  } finally {
    fs.rmSync(root, { recursive: true });
  }
  console.log(fs.existsSync(root));
}
