// Optional local verification. Run after npm run demo. No microphone or service credentials are required.
const assert = require('node:assert/strict');
const path = require('node:path');
const {pathToFileURL} = require('node:url');
const {chromium, webkit} = require('playwright');

// This is the same self-contained exercise visitors can save from the web.
// Never send the test text over a network, even on a failure.
async function checkFields(browser) {
  const page = await browser.newPage({offline:true, viewport:{width:1080,height:900}});
  const unexpected = [];
  page.on('request', req => {
    if (!/^(file|data):/.test(req.url())) unexpected.push('network request');
  });
  page.on('pageerror', e => unexpected.push(e.name));
  await page.goto(pathToFileURL(path.join(__dirname,'../../../docs/Field-check.html')).href);
  const fields = page.locator('#cases article');
  const report = page.locator('#report');
  const publicLink = page.locator('#next a');

  const multiline = fields.nth(1);
  const variants = [
    ['Before we merge can you check the Windows build?', 'Case or punctuation differs'],
    ['Before we merge, can you check the build?', 'Words differ'],
  ];
  const assertNoSamples = value => {
    for (const [sample] of variants) assert.equal(value.includes(sample), false);
  };
  for (const [sample, expected] of variants) {
    await multiline.getByRole('textbox').fill(sample);
    await multiline.getByRole('button', {name:/^Check/}).click();
    const summary = await report.inputValue();
    assert.ok(summary.split('\n').includes('Multiline - ' + expected), 'Expected ' + expected);
    assertNoSamples(summary);
  }
  await multiline.getByRole('button', {name:/^Wrong field/}).click();
  const privateSummary = await report.inputValue();
  assert.match(privateSummary, /^Private only/);
  assertNoSamples(privateSummary);
  assert.equal(await publicLink.isVisible(), false);
  await page.locator('#clear').click();

  const text = 'Only this fictional input belongs in the editor';
  for (const width of [1080, 340]) {
    await page.setViewportSize({width,height:900});
    assert.equal(await page.locator('body').evaluate(el => el.scrollWidth <= innerWidth),true);
    assert.equal(await publicLink.isVisible(),false);
    assert.equal(await page.locator('#copy').isDisabled(),true);
    for (let i=0; i<3; ++i) {
      const item = fields.nth(i);
      const sentence = await item.locator('.prompt').innerText();
      await item.getByRole('textbox').fill(i===0 ? text : sentence);
      await item.getByRole('button',{name:/^Check/}).click();
    }
    assert.equal(await publicLink.isVisible(),true);
    assert.equal(await publicLink.getAttribute('href'),'https://github.com/JavaScriptJohn/commabird/issues/5');
    assert.equal((await report.inputValue()).includes(text),false);
    assert.match(await report.inputValue(),/Editable - Matched/);
    const multiline = fields.nth(1);
    const samples = [
      ['Before we merge can you check the Windows build?', 'Case or punctuation differs'],
      ['Before we merge, can you check the build?', 'Words differ'],
    ];
    for (const [sample, label] of samples) {
      await multiline.getByRole('textbox').fill(sample);
      await multiline.getByRole('button',{name:/^Check/}).click();
      assert.equal(await multiline.getByRole('status').textContent(), label);
      const summary = await report.inputValue();
      assert.ok(summary.split('\n').includes('Multiline - ' + label));
      for (const [privateText] of samples) assert.equal(summary.includes(privateText),false);
    }
    await page.locator('#mode').selectOption({label:'Typed test'});
    assert.equal(await publicLink.isVisible(),false);
    await page.locator('#mode').selectOption({label:'Live'});
    await fields.first().getByRole('button',{name:/^Wrong field/}).click();
    // A delayed edit must not undo the private-only warning.
    await page.locator('#f0').dispatchEvent('input');
    await page.locator('#os').selectOption({label:'Linux'});
    assert.equal(await publicLink.isVisible(),false);
    assert.match(await report.inputValue(),/^Private only/);
    assert.equal(await page.locator('#private a').isVisible(),true);
    await page.locator('#clear').click();
    assert.equal(await page.locator('#f0').inputValue(),'');
    assert.equal(await page.locator('#f2').textContent(),'');
    assert.equal(await publicLink.isVisible(),false);
    assert.equal(await page.locator('#private a').isVisible(),false);
  }
  assert.deepEqual(unexpected, []);
  await page.close();
}

async function review(browserType) {
  const executablePath = browserType === chromium ? process.env.COMMABIRD_CHROMIUM : undefined;
  const browser = await browserType.launch({headless:true, executablePath});
  try {
    const page = await browser.newPage({
      viewport: {width:960, height:739},
      colorScheme:'light',
      reducedMotion:'reduce',
      offline:true,
    });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    page.on('request', req => { if (!req.url().startsWith('file:')) errors.push(new URL(req.url()).protocol); });
    page.setDefaultTimeout(7000);
    const app = page.frameLocator('#app');
    const call = page.frameLocator('#call');
    const chip = page.frameLocator('#chip');
    const view = name => page.locator('[data-view="' + name + '"]').click();
    const status = mode => page.frameLocator('#float').locator('.mode-' + mode).waitFor();
    // The preview loads fonts and several sandboxed frames on a cold start.
    // Wait for the app's ready state and final layout before the first click.
    const ready = async () => {
      const badge = app.locator('.hero .pill-badge.ready');
      await badge.waitFor({timeout: 20000});
      await badge.evaluate(async el => { await el.ownerDocument.fonts.ready; }, undefined, {timeout: 20000});
    };
    await page.goto(pathToFileURL(path.join(__dirname,'../dist/CommaBird.html')).href);
    await ready();
    await app.getByRole('button',{name:'Try a sample'}).click({timeout: 20000});
    await status('recording');
    await page.keyboard.press('Escape');
    await status('cancelled');
    assert.equal(await app.locator('#practice').inputValue(), '');
    await page.locator('#theme').click();
    for (const platform of ['Windows','Macintosh','Linux']) {
      await page.locator('#platform').selectOption(platform);
      await page.waitForFunction(platform => document.querySelector('#app').srcdoc.includes('"platform":"' + platform + '"'), platform);
      await ready();
      const top = () => app.locator('#practice').evaluate(el => el.getBoundingClientRect().top);
      const positions = [await top()];
      await app.getByRole('button',{name:'Try a sample'}).click();
      await status('recording');
      positions.push(await top());
      await app.getByRole('button',{name:'Finish sample'}).click();
      await status('processing');
      positions.push(await top());
      await status('done');
      positions.push(await top());
      assert.ok(Math.max(...positions) - Math.min(...positions) < 2, platform + ' moved the practice field');
      assert.equal((await app.locator('#practice').inputValue()).trim(), 'Let’s meet at four tomorrow.');
      await app.getByRole('button',{name:'History',exact:true}).click();
      const entry = app.locator('.entry').first();
      await entry.hover();
      await entry.getByRole('button',{name:'Show what you said'}).click();
      assert.match(await entry.locator('.raw').innerText(), /three no four/);
      await entry.getByRole('button',{name:'Copy'}).click();
      await app.locator('.preview-copy').waitFor();
      await app.getByRole('button',{name:'Done'}).click();
      await app.getByRole('button',{name:'Share',exact:true}).click();
      await app.getByText('Feed the bird',{exact:true}).waitFor();
      await app.getByRole('button',{name:'Copy Ko-fi link'}).click();
      await app.locator('.preview-copy').waitFor();
      assert.equal(await app.locator('.preview-copy textarea').inputValue(), 'https://ko-fi.com/johnsz');
      await app.getByRole('button',{name:'Done'}).click();
      await app.getByRole('button',{name:'Copy source link'}).click();
      await app.locator('.preview-copy').waitFor();
      assert.equal(await app.locator('.preview-copy textarea').inputValue(), 'https://github.com/JavaScriptJohn/commabird');
      await app.getByRole('button',{name:'Done'}).click();
      await app.getByRole('button',{name:'Settings',exact:true}).click();
      await app.getByRole('tab',{name:'System',exact:true}).click();
      await app.getByText('Runs in the background',{exact:true}).waitFor();
      const dock = app.getByRole('switch',{name:'Hide the Dock icon'});
      if (platform === 'Macintosh') {
        const checked = on => app.getByRole('switch',{name:'Hide the Dock icon',checked:on}).waitFor();
        await checked(false);
        await dock.press('Space');
        await checked(true);
        await app.getByRole('tab',{name:'General',exact:true}).click();
        await app.getByRole('tab',{name:'System',exact:true}).click();
        await checked(true);
        await dock.click();
        await checked(false);
      } else {
        assert.equal(await dock.count(), 0, 'Dock control shown on ' + platform);
      }
      console.log(browserType.name(), platform, 'Dock preference passed.');
    }
    await view('overlays');
    await page.locator('#chipState').selectOption('learn');
    await chip.getByRole('button',{name:'Add'}).click();
    await chip.locator('.mode-done').waitFor();
    await call.getByRole('button',{name:'Not now'}).click();
    await page.locator('#callAgain').click();
    await call.getByRole('button',{name:'Record call'}).click();
    await call.getByRole('button',{name:'Watch it live'}).click();
    await app.locator('.meeting.live').click();
    await view('overlays');
    await page.locator('#callState').selectOption('saved');
    await call.getByRole('button',{name:'Open transcript'}).click();
    await app.locator('.tx-row.open .tx-head').filter({hasText:'Weekly sync'}).waitFor();
    await view('setup');
    for (let step=1; step<=4; step++) {
      await app.getByText('Step ' + step + ' of 5',{exact:true}).waitFor();
      await app.locator('.setup-step .foot .primary').click();
    }
    await app.locator('.practice').focus();
    const keys = await app.locator('.stage-key kbd').count() > 1 ? ['Control','Alt','KeyJ'] : ['ControlRight'];
    for (const key of keys) await page.keyboard.down(key);
    await page.waitForTimeout(550);
    for (const key of keys.reverse()) await page.keyboard.up(key);
    await app.locator('.lesson-done').waitFor();
    assert.equal((await app.locator('.practice').inputValue()).trim(), 'Hello from CommaBird.');
    assert.deepEqual(errors, []);
    await checkFields(browser);
    console.log(browserType.name(), 'passed offline preview and private reporting checks.');
  } finally {
    await browser.close();
  }
}

(async () => {
  for (const browser of [chromium, webkit]) await review(browser);
})().catch(err => {console.error(err); process.exitCode = 1;});
