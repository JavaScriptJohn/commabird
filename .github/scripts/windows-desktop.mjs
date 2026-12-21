// Exercise each real destination in a disposable, interactive Windows session.
// A normal Rust test filter can succeed with zero matching tests.
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {createReadStream, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const env = process.env;
if (process.platform !== 'win32' || env.COMMABIRD_RUNNER !== 'github-hosted' ||
    env.COMMABIRD_DISPOSABLE_WINDOWS_DESKTOP !== '1') {
  throw new Error('Requires a disposable GitHub-hosted Windows desktop.');
}

function powershell(command, extra = {}) {
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', command],
    {env: {...env, ...extra}, stdio: 'inherit', windowsHide: true});
}
powershell('if (-not [Environment]::UserInteractive -or [Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) { throw "No interactive desktop" }');

function test(name, browser = false) {
  const target = browser
    ? ['--manifest-path', 'apps/desktop/engine-tests/Cargo.toml', '--test', 'windows_focus']
    : ['--manifest-path', 'apps/desktop/src-tauri/Cargo.toml', '--lib'];
  const output = execFileSync('cargo.exe',
    ['test', '--locked', ...target, '--', '--ignored', '--exact', name, '--nocapture'],
    {encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], windowsHide: true});
  process.stdout.write(output);
  if (!/^test result: ok\. 1 passed;/m.test(output)) throw new Error('Missing Windows test ' + name);
}

async function runtime(dir, name, url, sha256) {
  const zip = join(dir, name + '.zip');
  const dest = join(dir, name);
  execFileSync('curl.exe', ['--fail', '--silent', '--show-error', '--location', '--retry', '3',
    '--proto', '=https', '--output', zip, url], {stdio: 'inherit', windowsHide: true});
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(zip)) hash.update(chunk);
  if (hash.digest('hex') !== sha256) throw new Error('Unable to verify ' + name);
  powershell("$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; " +
    '[IO.Compression.ZipFile]::ExtractToDirectory($env:COMMABIRD_ZIP, $env:COMMABIRD_DEST)',
    {COMMABIRD_ZIP: zip, COMMABIRD_DEST: dest});
  return dest;
}

test('dictation::windows_test::paste_and_replace');
const dir = mkdtempSync(join(tmpdir(), 'commabird-test-'));
try {
  const chrome = await runtime(dir, 'chrome',
    'https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.107/win64/chrome-win64.zip',
    '7eac7362d6c9208bcc0add657aa0ea3db41d04f053c8315fed47e0fd36503b99');
  env.COMMABIRD_TEST_CHROME = join(chrome, 'chrome-win64', 'chrome.exe');
  test('browser_fields', true);

  const electron = await runtime(dir, 'electron',
    'https://github.com/electron/electron/releases/download/v45.7.0/electron-v45.7.0-win32-x64.zip',
    '911cf1d9f6f0af55971f53a3e316b5c22706eaba6c54095f976446932c3cfd82');
  env.COMMABIRD_TEST_ELECTRON = join(electron, 'electron.exe');
  test('dictation::windows_test::electron_composer');
} finally {
  rmSync(dir, {recursive: true, force: true, maxRetries: 8, retryDelay: 250});
}
