// Exercise each real destination in a disposable, interactive Windows session.
// A normal Rust test filter can succeed with zero matching tests.
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {closeSync, createReadStream, mkdtempSync, openSync, readFileSync, rmSync} from 'node:fs';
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
  console.log('Starting ' + name);
  const target = browser
    ? ['--manifest-path', 'apps/desktop/engine-tests/Cargo.toml', '--test', 'windows_focus']
    : ['--manifest-path', 'apps/desktop/src-tauri/Cargo.toml', '--lib'];
  // Browser helpers can inherit a pipe even after the test process exits.
  // A temporary file lets us check the exact count without waiting for EOF.
  const report = join(dir, name.split('::').pop() + '.txt');
  const fd = openSync(report, 'w');
  let output;
  try {
    execFileSync('cargo.exe',
      ['test', '--locked', ...target, '--', '--ignored', '--exact', name, '--nocapture'],
      {stdio: ['ignore', fd, fd], timeout: 240_000});
  } finally {
    closeSync(fd);
    output = readFileSync(report, 'utf8');
    process.stdout.write(output);
  }
  if (!/^test result: ok\. 1 passed;/m.test(output)) throw new Error('Missing Windows test ' + name);
}

async function runtime(dir, name, url, sha256) {
  console.log('Downloading and verifying ' + name);
  const zip = join(dir, name + '.zip');
  const dest = join(dir, name);
  execFileSync('curl.exe', ['--fail', '--silent', '--show-error', '--location', '--retry', '3',
    '--proto', '=https', '--connect-timeout', '15', '--max-time', '120',
    '--retry-max-time', '180', '--output', zip, url], {stdio: 'inherit', windowsHide: true});
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(zip)) hash.update(chunk);
  if (hash.digest('hex') !== sha256) throw new Error('Unable to verify ' + name);
  powershell("$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; " +
    '[IO.Compression.ZipFile]::ExtractToDirectory($env:COMMABIRD_ZIP, $env:COMMABIRD_DEST)',
    {COMMABIRD_ZIP: zip, COMMABIRD_DEST: dest});
  return dest;
}

async function browserFields() {
  const chrome = await runtime(dir, 'chrome',
    'https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.107/win64/chrome-win64.zip',
    '7eac7362d6c9208bcc0add657aa0ea3db41d04f053c8315fed47e0fd36503b99');
  env.COMMABIRD_TEST_CHROME = join(chrome, 'chrome-win64', 'chrome.exe');
  test('browser_fields', true);
}

async function desktopFields() {
  test('dictation::windows_test::paste_and_replace');
  const electron = await runtime(dir, 'electron',
    'https://github.com/electron/electron/releases/download/v45.7.0/electron-v45.7.0-win32-x64.zip',
    '911cf1d9f6f0af55971f53a3e316b5c22706eaba6c54095f976446932c3cfd82');
  env.COMMABIRD_TEST_ELECTRON = join(electron, 'electron.exe');
  test('dictation::windows_test::electron_composer');
}

// On the hosted image the browser sandbox cannot read executables in TEMP.
// Keep the sandbox enabled and inherit the system's normal program ACLs.
const dir = mkdtempSync(join(env.ProgramFiles, 'commabird-test-'));
try {
  if (process.argv[2] === 'chrome') await browserFields();
  else if (process.argv[2] === 'desktop') await desktopFields();
  else throw new Error('Choose chrome or desktop.');
} finally {
  rmSync(dir, {recursive: true, force: true, maxRetries: 8, retryDelay: 250});
}
