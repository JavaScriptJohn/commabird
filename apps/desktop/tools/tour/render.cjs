// Capture our real simulated app, with networking off and no microphone access.
// Only the tour, its captions, a poster and the checked demo leave the runner.
const fs = require('node:fs');
const path = require('node:path');
const {pathToFileURL} = require('node:url');
const {spawn} = require('node:child_process');
const {once} = require('node:events');
const assert = require('node:assert/strict');
const {chromium} = require('playwright');

const output = process.argv[2];
const desktop = path.resolve(__dirname, '../..');
const encoded = (bytes, mime='image/png') => 'data:' + mime + ';base64,' + bytes.toString('base64');
const decode = url => Buffer.from(url.slice(url.indexOf(',')+1), 'base64');
const sample = 'Let’s meet at four tomorrow.';
const original = 'um let’s meet at three no four tomorrow';

async function capture(browser) {
  const page = await browser.newPage({
    viewport: {width:1040, height:790}, deviceScaleFactor:2,
    colorScheme:'light', reducedMotion:'reduce', offline:true, timezoneId:'UTC',
  });
  const unexpected = [];
  page.on('request', req => { if (!req.url().startsWith('file:')) unexpected.push('network'); });
  page.on('pageerror', e => unexpected.push(e.name));
  await page.clock.setFixedTime(new Date('2026-12-21T09:00:00Z'));
  await page.goto(pathToFileURL(path.join(desktop, 'dist/CommaBird.html')).href);
  const app = page.frameLocator('#app');
  const button = name => app.getByRole('button',{name,exact:true});
  const field = app.locator('#practice');
  const area = page.locator('#desktop');
  await app.locator('.hero .pill-badge.ready').waitFor();
  await field.evaluate(async el => { await el.ownerDocument.fonts.ready; });
  const {x,y,width,height} = await area.boundingBox();
  const shots = {}, targets = {};
  const target = async (name, locator) => {
    const rect = await locator.boundingBox();
    assert.ok(rect && rect.width > 0 && rect.height > 0, name);
    targets[name] = {x:rect.x-x,y:rect.y-y,w:rect.width,h:rect.height};
  };
  const snap = async name => {
    shots[name] = encoded(await area.screenshot({animations:'disabled',caret:'hide'}));
  };
  await target('start',button('Try a sample'));
  await target('history',button('History'));
  await target('hero',app.locator('.hero'));
  await target('field',app.locator('.scratchpad'));
  await snap('ready');
  await button('Try a sample').click();
  await page.frameLocator('#float').locator('.mode-recording').waitFor();
  await target('stop',button('Finish sample'));
  await snap('speaking');
  await button('Finish sample').click();
  await page.frameLocator('#float').locator('.mode-done').waitFor();
  await page.locator('#float').waitFor({state:'hidden'});
  assert.equal((await field.inputValue()).trim(),sample);
  await snap('done');
  await button('History').click();
  const first = app.locator('.entry').first();
  await first.hover();
  const eye = first.getByRole('button',{name:'Show what you said'});
  await target('eye',eye);
  await snap('history');
  await eye.click();
  await first.locator('.raw').waitFor();
  assert.equal((await first.locator('.raw').innerText()).trim(),original);
  assert.equal((await first.locator('.text').innerText()).trim(),sample);
  await page.mouse.move(0,0);
  await target('pair',first);
  await snap('compare');
  await page.close();
  assert.deepEqual(unexpected, []);
  return {width,height,targets,shots,sample,original};
}

async function render(browser) {
  const data = await capture(browser);
  const graphic = await browser.newPage({offline:true,viewport:{width:1920,height:1080}});
  await graphic.setContent('<!doctype html><html lang="en"><title>CommaBird tour</title><canvas width="1920" height="1080"></canvas></html>');
  const font = name => encoded(fs.readFileSync(require.resolve(name)), 'font/woff2');
  data.fonts = [
    ['Inter',font('@fontsource-variable/inter/files/inter-latin-wght-normal.woff2'),{weight:'100 900'}],
    ['Display',font('@fontsource/instrument-serif/files/instrument-serif-latin-400-normal.woff2'),{}],
    ['Display',font('@fontsource/instrument-serif/files/instrument-serif-latin-400-italic.woff2'),{style:'italic'}],
  ];
  data.shots.bird = encoded(fs.readFileSync(path.join(desktop,'brand/commabird.png')));
  await graphic.addScriptTag({path:path.join(__dirname,'scene.js')});
  await graphic.evaluate(data => window.prepare(data),data);
  const poster = await graphic.evaluate(() => window.frame(1.75, 'image/webp'));
  assert.ok(poster.startsWith('data:image/webp'));
  fs.writeFileSync(path.join(output,'CommaBird-poster.webp'),decode(poster));
  fs.copyFileSync(path.join(__dirname,'captions.vtt'),path.join(output,'CommaBird-tour.vtt'));

  const encoder = spawn('ffmpeg',[
    '-nostdin','-loglevel','error','-xerror','-f','image2pipe','-framerate','30','-vcodec','mjpeg','-i','pipe:0',
    '-an','-map_metadata','-1','-vf','scale=in_range=full:out_range=tv:out_color_matrix=bt709,format=yuv420p',
    '-colorspace','bt709','-color_primaries','bt709','-color_trc','bt709',
    '-c:v','libx264','-crf','16','-preset','fast','-movflags','+faststart','-y',path.join(output,'CommaBird-tour.mp4'),
  ],{stdio:['pipe','ignore','inherit']});
  const exit = once(encoder,'exit');
  try {
    for (let i=0; i<900; ++i) {
      const jpeg = decode(await graphic.evaluate(i => window.frame(i/30,'image/jpeg'),i));
      if (!encoder.stdin.write(jpeg)) await once(encoder.stdin,'drain');
      if (i%150===0) console.log('Rendered',i/30,'seconds.');
    }
  } finally {
    encoder.stdin.end();
  }
  assert.equal((await exit)[0],0);
}

(async () => {
  const browser = await chromium.launch({headless:true});
  try { await render(browser); } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exitCode = 1; });
