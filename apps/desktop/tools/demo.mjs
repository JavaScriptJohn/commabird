import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { build } from 'vite';
import react from '@vitejs/plugin-react';

const source = async file => (await readFile(file, 'utf8')).trim();
const asset = async file => 'data:image/png;base64,' + (await readFile(file)).toString('base64');
const previews = {};
const objects = [];
function stash(text) {
  // The same embedded fonts and artwork occur in several independent views.
  return text.replace(/data:[-\/\w.+]+;base64,[\w+/=]{256,}/g, data => {
    const i = objects.indexOf(data);
    return '@@resource-' + (i < 0 ? objects.push(data) - 1 : i) + '@@';
  });
}
for (const name of ['main', 'pill', 'callcard', 'picker']) {
  const { output } = await build({
    configFile: false,
    envFile: false,
    plugins: [react()],
    define: {
      'location.search': 'window.previewOptions.search',
      'location.hash': 'window.previewOptions.hash',
      'navigator.userAgent': 'window.previewOptions.platform',
      'navigator.clipboard': 'window.previewClipboard',
    },
    build: {
      write: false, target: 'es2020', cssCodeSplit: false, assetsInlineLimit: () => true,
      rollupOptions: { input: 'src/' + name + '.tsx', output: { format: 'iife', inlineDynamicImports: true } },
    },
  });
  const chunks = output.filter(x => x.type === 'chunk');
  const css = output.filter(x => x.type === 'asset' && x.fileName.endsWith('.css'));
  if (chunks.length !== 1 || css.length !== 1 || output.length !== 2) throw Error('Unexpected external asset for ' + name);
  previews[name] = { script: stash(chunks[0].code), css: stash(css[0].source) };
}
const data = JSON.stringify({
  previews, objects,
  bird: await asset('src-tauri/icons/128x128.png'),
  tray: await asset('src-tauri/icons/tray.png'),
  notices: await source('../../docs/UI-NOTICES.txt'),
}).replaceAll('<', '\\u003c');
const html = (await source('tools/studio.html')).replace('/* PREVIEW_DATA */', () => data);
await mkdir('dist', {recursive: true});
await writeFile('dist/CommaBird.html', html);
console.log('Open apps/desktop/dist/CommaBird.html in a browser.');
