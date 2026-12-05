import { createRequire } from 'module';
import path from 'path';
import { afterEach, describe, expect, it } from 'vitest';

/**
 * The Windows installer is built by electron-builder, which runs NSIS through
 * the `makensis.cmd` wrapper of its toolset, spawned by `builder-util` with
 * cross-spawn. Some of the NSIS commands it passes carry double quotes of
 * their own (`-XOutFile "D:\...\WarrenVPN-Beta-<v>_x64.__uninstaller.exe"`).
 *
 * cross-spawn 7.1 escapes the double quotes of an argument handed to a batch
 * file by doubling them. makensis then reads such a command as a string that
 * never ends, and refuses it: the beta-v1.1.62 Windows build failed with
 * "unterminated string parsing line at <command line>:42", while 1.1.61, built
 * by cross-spawn 7.0.6, which escapes them with a backslash, packed fine.
 *
 * Nothing but a release tag runs that packaging step, so this suite pins the
 * form the copy of cross-spawn that `builder-util` loads gives such a command,
 * on any host: the same parse a Windows build runs.
 */

const builderUtilRequire = createRequire(
  createRequire(import.meta.url).resolve('builder-util/package.json'),
);
const crossSpawnDir = path.dirname(builderUtilRequire.resolve('cross-spawn/package.json'));

const platform = Object.getOwnPropertyDescriptor(process, 'platform')!;

afterEach(() => {
  Object.defineProperty(process, 'platform', platform);
});

// cross-spawn reads the platform once, when its parser loads, so it is loaded
// fresh under a Windows platform for each case.
function parseAsOnWindows(command: string, args: string[]): string[] {
  Object.defineProperty(process, 'platform', { ...platform, value: 'win32' });
  const parsePath = builderUtilRequire.resolve(path.join(crossSpawnDir, 'lib', 'parse.js'));
  for (const id of Object.keys(builderUtilRequire.cache)) {
    if (id.startsWith(crossSpawnDir)) {
      delete builderUtilRequire.cache[id];
    }
  }
  const parse = builderUtilRequire(parsePath) as (
    command: string,
    args: string[],
    options: object,
  ) => { args: string[] };
  return parse(command, args, {}).args;
}

describe('the NSIS command line electron-builder hands makensis.cmd', () => {
  const outFile =
    '-XOutFile "D:\\a\\warren-app\\dist\\WarrenVPN-Beta-1.1.62_x64.__uninstaller.exe"';

  it('escapes the quotes inside an NSIS command with a backslash, the form makensis reads', () => {
    const args = parseAsOnWindows('C:\\nsis-bundle\\makensis.cmd', ['-WX', outFile, '-']);
    const commandLine = args[args.length - 1];

    expect(
      commandLine,
      'a doubled quote ends the string for makensis and fails the Windows build',
    ).not.toContain('""D:');
    expect(commandLine).toContain('\\^"D:\\a\\warren-app\\dist\\WarrenVPN-Beta-1.1.62_x64');
  });
});
