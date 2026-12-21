// Run through npm so the CLI version and the rest of the desktop build agree.
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { copyFile, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const cli = createRequire(import.meta.url).resolve('@tauri-apps/cli/tauri.js');
const run = args => execFileSync(process.execPath, [cli, ...args], { stdio: 'inherit' });
// The CLI writes ICNS resources in varying order. Keep payloads intact and
// pair the two legacy images with their alpha masks for reproducible builds.
async function orderMacIcons(path) {
  const file = await readFile(path);
  const order = ['is32', 's8mk', 'il32', 'l8mk', 'ic07', 'ic08', 'ic09', 'ic10', 'ic11', 'ic12', 'ic13', 'ic14'];
  if (file.toString('ascii', 0, 4) !== 'icns' || file.readUInt32BE(4) !== file.length) throw Error('Invalid ICNS header');
  const icons = new Map();
  for (let offset = 8; offset < file.length;) {
    const kind = file.toString('ascii', offset, offset + 4);
    const size = file.readUInt32BE(offset + 4);
    if (size < 8 || offset + size > file.length || icons.has(kind) || !order.includes(kind)) {
      throw Error('Unexpected ICNS resource ' + kind);
    }
    icons.set(kind, file.subarray(offset, offset + size));
    offset += size;
  }
  if (icons.size !== order.length) throw Error('Missing ICNS resolution');
  await writeFile(path, Buffer.concat([file.subarray(0, 8), ...order.map(key => icons.get(key))]));
}

const dir = await mkdtemp(join(tmpdir(), 'commabird-icons-'));
try {
  run(['icon', 'brand/commabird.png', '--output', dir]);
  await orderMacIcons(join(dir, 'icon.icns'));
  for (const file of await readdir(dir, { withFileTypes: true })) {
    // Omit the mobile directories. Only the desktop icon set is bundled.
    if (file.isFile()) await copyFile(join(dir, file.name), join('src-tauri/icons', file.name));
  }
  run(['icon', 'brand/tray.svg', '--png', '144', '--output', dir]);
  await copyFile(join(dir, '144x144.png'), 'src-tauri/icons/tray.png');
} finally {
  await rm(dir, { recursive: true, force: true });
}
