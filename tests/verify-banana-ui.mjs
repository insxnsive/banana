#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, readdir, realpath, rm, stat } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const testsDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(testsDir, '..');
const defaultTarget = resolve(repoRoot, 'ui', 'Banana-07.html');
const knownFailuresFile = resolve(testsDir, 'ui-known-failures.json');
const usage = 'Usage: node tests/verify-banana-ui.mjs [--strict] [<path-to-html> | --target=<path-to-html>]';
const widths = { phone: [390, 844], small: [320, 568], desktop: [1366, 768] };
const viewports = [widths.small, widths.phone, [720, 800], [768, 1024], widths.desktop, [640, 420]];
const checks = [];
const clickOptions = { timeout: 1600 };

class CheckFailure extends Error {}

function check(condition, detail) {
  if (!condition) throw new CheckFailure(detail);
}

function equal(actual, expected, detail) {
  check(JSON.stringify(actual) === JSON.stringify(expected),
    `${detail}. Expected ${JSON.stringify(expected)}; observed ${JSON.stringify(actual)}.`);
}

function test(group, viewport, name, run) {
  checks.push({ viewport, name: `[${group} ${viewport.join('x')}] ${name}`, run });
}

function argumentsFor(args) {
  const strict = args.includes('--strict');
  const rest = args.filter(arg => arg !== '--strict');
  if (rest.length === 0) return { strict, target: defaultTarget };
  if (rest.length !== 1 || (rest[0].startsWith('-') && !rest[0].startsWith('--target='))) {
    throw new Error(usage.replace('Usage: ', 'Use '));
  }
  const path = rest[0].replace(/^--target=/, '');
  if (!path) throw new Error('Supply a nonempty HTML file path.');
  return { strict, target: resolve(path) };
}

// The ratchet: known failures may fail, but a listed check that passes, a listed name that
// matches no check, or an unlisted failure all make the run fail.
async function loadKnownFailures() {
  if (!existsSync(knownFailuresFile)) return null;
  const data = JSON.parse(await readFile(knownFailuresFile, 'utf8'));
  if (data?.version !== 1 || !Array.isArray(data.failures) || data.failures.some(name => typeof name !== 'string')) {
    throw new Error('tests/ui-known-failures.json must look like { "version": 1, "failures": ["..."] }.');
  }
  return new Set(data.failures);
}

const mimeTypes = {
  '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json', '.svg': 'image/svg+xml', '.png': 'image/png',
  '.jpeg': 'image/jpeg', '.jpg': 'image/jpeg', '.webp': 'image/webp',
  '.woff': 'font/woff', '.woff2': 'font/woff2',
};

async function serve(file, html) {
  const root = dirname(file);
  const entry = '/' + encodeURIComponent(basename(file));
  const server = createServer(async (request, response) => {
    try {
      if (request.method !== 'GET') return response.writeHead(405).end();
      const pathname = new URL(request.url, 'http://127.0.0.1').pathname;
      if (pathname === entry) return response.writeHead(200, { 'content-type': mimeTypes['.html'] }).end(html);
      if (pathname === '/favicon.ico') return response.writeHead(204).end();
      const segments = decodeURIComponent(pathname).slice(1).split('/');
      if (segments.some(part => !part || part.startsWith('.') || /[:\\]/.test(part))) {
        return response.writeHead(404).end();
      }
      const asset = await realpath(resolve(root, ...segments));
      const fromRoot = relative(root, asset);
      const type = mimeTypes[extname(asset).toLowerCase()];
      if (isAbsolute(fromRoot) || fromRoot === '..' || fromRoot.startsWith('..' + sep)
          || !type || !(await stat(asset)).isFile()) return response.writeHead(404).end();
      response.writeHead(200, { 'content-type': type }).end(await readFile(asset));
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((ready, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', ready);
  });
  const origin = `http://127.0.0.1:${server.address().port}`;
  return { server, origin, url: origin + entry };
}

async function chromiumPath(chromium) {
  if (process.env.BANANA_CHROMIUM_EXE) return resolve(process.env.BANANA_CHROMIUM_EXE);
  const expected = chromium.executablePath();
  if (existsSync(expected)) return expected;
  // Reuse an installed Playwright Chromium on this Windows machine before downloading one.
  if (process.platform === 'win32') {
    const cache = resolve(expected, '../../..');
    const folders = await readdir(cache).catch(() => []);
    const revisions = folders.filter(folder => /^chromium-\d+$/.test(folder))
      .sort((a, b) => Number(b.slice(9)) - Number(a.slice(9)));
    for (const folder of revisions) {
      const candidate = resolve(cache, folder, relative(resolve(expected, '../..'), expected));
      if (existsSync(candidate)) return candidate;
    }
  }
  throw new Error('Chromium is missing. Install it with npx playwright install chromium or set BANANA_CHROMIUM_EXE.');
}

const exactButton = (within, name) => within.getByRole('button', { name, exact: typeof name === 'string' });
const footer = page => page.locator('footer');
const section = page => page.locator('section');
const article = page => page.locator('article');
const search = page => page.locator('#query');
const notice = page => page.locator('#notice');
const choice = page => page.locator('#choice');
const row = (page, name) => article(page).locator('.row').filter({ has: page.getByText(name, { exact: true }) });
const playNext = (page, name) => exactButton(section(page), `Play ${name} next`);
const showQueue = page => page.locator('body').evaluate(el => el.classList.contains('showQ'));
const focusIs = locator => locator.evaluate(el => document.activeElement === el);

async function state(page) {
  return page.evaluate(() => ({
    current: title(current), currentKey: current.key, playing, elapsed: t,
    source: titles[source], history: historyList.length,
    queue: q.map(e => ({ key: e.key, name: title(e), pick: e.from === null })),
  }));
}

async function makePage(browser, site, [width, height]) {
  const touch = width <= 720;
  const context = await browser.newContext({
    viewport: { width, height }, isMobile: touch, hasTouch: touch,
    deviceScaleFactor: 1, reducedMotion: 'reduce', serviceWorkers: 'block',
  });
  try {
    await context.route('**/*', route =>
      new URL(route.request().url()).origin === site.origin ? route.continue() : route.abort());
    await context.routeWebSocket('**/*', socket => socket.close());
    const page = await context.newPage();
    page.setDefaultTimeout(clickOptions.timeout);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.clock.install({ time: new Date('2025-01-01T00:00:00Z') });
    await page.clock.pauseAt(new Date('2025-01-01T00:00:01Z'));
    await page.goto(site.url, { waitUntil: 'load', timeout: 6000 });
    await footer(page).locator('.controls').waitFor();
    return { context, page, errors };
  } catch (error) {
    await context.close();
    throw error;
  }
}

async function openQueue(page, width) {
  if (width <= 720 && !(await showQueue(page))) {
    await page.locator('.dock [data-tab="7"]').click();
  }
  check(await article(page).isVisible(), 'Queue is not visible.');
}

async function goHome(page) {
  await page.locator('[data-tab="6"]:visible').click();
  check(await section(page).getByRole('heading', { name: 'Home', exact: true }).isVisible(), 'Home did not open.');
}

async function emptyQueue(page, width) {
  await openQueue(page, width);
  await page.locator('#editQ').click();
  const count = (await state(page)).queue.length;
  for (let i = 0; i < count; i++) await exactButton(article(page), /^Remove .+ at position /).first().click();
  equal((await state(page)).queue.length, 0, 'Queue should be empty');
  check(await page.locator('#editQ').isDisabled(), 'Empty Queue still offers Edit queue.');
}

async function clickUndo(page) {
  const button = exactButton(notice(page), /^Undo\b/i);
  check(await button.isVisible(), 'Undo is missing from the notification.');
  await button.click();
  return (await notice(page).innerText()).trim();
}

async function tabTo(page, selector, maxTabs = 32) {
  for (let i = 0; i < maxTabs; i++) {
    await page.keyboard.press('Tab');
    if (await page.evaluate(sel => document.activeElement.matches(sel), selector)) return;
  }
  throw new CheckFailure(`Tab did not reach ${selector} within ${maxTabs} key presses.`);
}

const overlaps = (a, b) => a && b && a.x < b.x + b.width && b.x < a.x + a.width
  && a.y < b.y + b.height && b.y < a.y + a.height;

async function bottomCard(panel) {
  const last = panel.locator('.row').last();
  // Put the final row near the player without testing a point clipped by the scrolling panel.
  await last.evaluate(el => {
    const panel = el.closest('section,article');
    panel.scrollTop += el.getBoundingClientRect().bottom - panel.getBoundingClientRect().bottom + 2;
  });
  return last;
}

async function bottomLibraryCard(page) {
  await page.locator('.dock [data-tab="3"]').click();
  return bottomCard(section(page));
}

async function edgeTap(page, target, edge) {
  const expected = await target.boundingBox();
  check(expected, `The ${edge} edge target did not have a box.`);
  const x = Math.round(expected.x + expected.width / 2);
  const y = edge === 'bottom' ? Math.floor(expected.y + expected.height - 2) : Math.ceil(expected.y + 2);
  const hit = await target.evaluate((el, point) => {
    const actual = document.elementFromPoint(point.x, point.y);
    return { correct: el.contains(actual), receiver: actual?.id || actual?.closest('button')?.getAttribute('aria-label') || actual?.tagName || 'none' };
  }, { x, y });
  const before = (await state(page)).elapsed;
  await page.touchscreen.tap(x, y);
  const after = (await state(page)).elapsed;
  check(hit.correct && after === before,
    `Tap at ${edge} edge hit ${hit.receiver}; elapsed changed from ${before}s to ${after}s.`);
}

for (const viewport of [widths.phone, widths.small]) {
  test('1 Mini-player', viewport, 'compact progress is at most 3px and passive', async page => {
    const progress = await footer(page).locator('#seek').evaluate(el => ({
      height: el.getBoundingClientRect().height,
      passive: getComputedStyle(el).pointerEvents === 'none' ||
        el.matches(':disabled,[tabindex="-1"],[aria-hidden="true"]') ||
        (!el.matches('input,button,[role="slider"]') && el.tabIndex < 0),
    }));
    check(progress.height > 0 && progress.height <= 3 && progress.passive,
      `Compact #seek is ${progress.height}px high and ${progress.passive ? 'passive' : 'interactive'}.`);
  });

  test('1 Mini-player', viewport, 'compact progress avoids card, cover and transport', async page => {
    const compact = await footer(page).locator('#seek').boundingBox();
    const targets = [
      ['last Library card', await bottomLibraryCard(page)],
      ['cover', exactButton(footer(page), 'Expand player')],
      ...['Previous', 'Play simulation', 'Next'].map(name => [name, exactButton(footer(page), name)]),
    ];
    const bad = [];
    for (const [label, locator] of targets) {
      const box = await locator.boundingBox();
      check(box, `${label} had no visible box.`);
      if (overlaps(compact, box)) bad.push(label);
    }
    await openQueue(page, viewport[0]);
    const last = await (await bottomCard(article(page))).boundingBox();
    if (overlaps(compact, last)) bad.push('last Queue card');
    check(bad.length === 0, `Compact #seek overlaps ${bad.join(', ')}.`);
  });

  for (const name of ['Previous', 'Play simulation', 'Next', 'Expand player']) {
    test('1 Mini-player', viewport, `${name} top-edge tap does not seek`,
      page => edgeTap(page, exactButton(footer(page), name), 'top'));
  }
  test('1 Mini-player', viewport, 'last Library card bottom-edge tap does not seek', async page => {
    await edgeTap(page, await bottomLibraryCard(page), 'bottom');
  });
  test('1 Mini-player', viewport, 'last Queue card bottom-edge tap does not seek', async page => {
    await openQueue(page, viewport[0]);
    await edgeTap(page, await bottomCard(article(page)), 'bottom');
  });

  test('1 Mini-player', viewport, 'Tab and Shift+Tab skip compact progress', async page => {
    const hits = [];
    for (const key of ['Tab', 'Shift+Tab']) {
      await search(page).focus();
      for (let i = 0; i < 64; i++) {
        await page.keyboard.press(key);
        const id = await page.evaluate(() => document.activeElement.id);
        if (id === 'query') break;
        if (id === 'seek') {
          hits.push(key);
          break;
        }
      }
    }
    check(hits.length === 0, `Compact #seek received keyboard focus via ${hits.join(' and ')}.`);
  });

  test('1 Mini-player', viewport, 'Listening room slider is at least 44px high', async page => {
    await exactButton(footer(page), 'Expand player').click();
    const box = await page.locator('#stage[open] #stageSeek').boundingBox();
    check(box?.height >= 44, `Listening room #stageSeek height is ${box?.height ?? 'missing'}px.`);
  });

  test('1 Mini-player', viewport, 'Listening room commits pointer click, drag and ArrowRight', async page => {
    await exactButton(footer(page), 'Expand player').click();
    const slider = page.locator('#stage[open] #stageSeek');
    const box = await slider.boundingBox();
    check(box, 'Listening room slider is not visible.');
    const point = fraction => ({ x: box.x + fraction * box.width, y: box.y + box.height / 2 });
    const middle = point(0.5);
    await page.mouse.click(middle.x, middle.y);
    const clicked = (await state(page)).elapsed;
    check(clicked > 0 && clicked < 222, `Slider click left elapsed at ${clicked}s.`);
    await page.mouse.move(middle.x, middle.y);
    await page.mouse.down();
    await page.mouse.move(point(0.8).x, middle.y, { steps: 8 });
    equal((await state(page)).elapsed, clicked, 'Drag preview should wait until release to commit');
    await page.mouse.up();
    const dragged = (await state(page)).elapsed;
    check(dragged > clicked, `Slider drag committed ${dragged}s after a ${clicked}s click.`);
    await slider.press('ArrowRight');
    check((await state(page)).elapsed > dragged, 'ArrowRight did not advance elapsed time.');
  });
}

for (const viewport of [widths.phone, widths.desktop]) {
  test('2 Undo focus', viewport, 'Home Undo restores count and leaves a visible focus target', async page => {
    await playNext(page, 'Harbor (Live)').click();
    equal((await state(page)).queue.length, 5, 'Play next setup should add one entry');
    await clickUndo(page);
    equal((await state(page)).queue.length, 4, 'Undo should restore the original count');
    check(!(await showQueue(page)) && await section(page).getByRole('heading', { name: 'Home', exact: true }).isVisible(),
      'Undo left Home or opened mobile Queue.');
    const focused = await page.evaluate(() => {
      const el = document.activeElement;
      return {
        label: el.id ? '#' + el.id : el.getAttribute('aria-label') || el.tagName,
        control: el.matches('button, input, select, textarea, a[href], [role="button"], [role="tab"]') &&
          !el.matches(':disabled,[aria-disabled="true"]') && el.checkVisibility({ visibilityProperty: true }),
      };
    });
    check(focused.control && focused.label !== '#query',
      `Home remained active with 4 songs, but Undo focused ${focused.label}.`);
  });

  test('2 Undo focus', viewport, 'obsolete notification leaves an empty Queue unchanged', async page => {
    await openQueue(page, viewport[0]);
    await page.locator('#editQ').click();
    await exactButton(row(page, 'Blue Hour'), /^Remove Blue Hour at position /).click();
    await goHome(page);
    await playNext(page, 'Harbor (Live)').click();
    await openQueue(page, viewport[0]);
    const oldButton = exactButton(notice(page), /^Undo\b/i);
    const oldNotice = await oldButton.elementHandle();
    check(oldNotice, 'Play next did not publish an Undo button.');
    // Consume the entry before its notification timer fires. Next leaves that specific
    // notice in place while the remaining entries play. Blue Hour's removal is still undoable.
    const queued = (await state(page)).queue.length;
    for (let i = 0; i < queued; i++) await exactButton(footer(page), 'Next').click();
    check(await page.locator('#editQ').isDisabled(), 'Expired Undo setup did not disable Edit queue.');
    const before = await state(page);
    if (await oldButton.isVisible() && await oldButton.isEnabled()) {
      await oldButton.click();
    } else {
      // Also cover edits whose UI has already retired the original control.
      await oldNotice.evaluate(el => el.click());
    }
    const after = await state(page);
    equal(after.queue, before.queue, 'Expired Undo must not restore or alter any pending entries');
    equal(after.currentKey, before.currentKey, 'Expired Undo must not change the current occurrence');
    check(await article(page).isVisible() && await page.locator('#editQ').isDisabled(),
      'Expired Undo left the open, empty Queue.');
    const find = exactButton(article(page), 'Find a song');
    const focused = await page.evaluate(() => document.activeElement.id || document.activeElement.tagName);
    check(await find.isVisible() && await find.isEnabled() && await focusIs(find),
      `Empty Queue kept its entries, but expired Undo focused ${focused} instead of Find a song.`);
  });
}

test('3 Search + Queue', widths.phone, 'Tab into Search and Shift+Tab out leave Queue open', async page => {
  await openQueue(page, widths.phone[0]);
  await tabTo(page, '#query');
  const openOnFocus = await showQueue(page);
  await page.keyboard.press('Shift+Tab');
  const openAfterLeaving = await showQueue(page);
  check(!(await focusIs(search(page))), 'Shift+Tab failed to leave Search.');
  check(openOnFocus && openAfterLeaving,
    `Mobile Queue open when Tab focused Search: ${openOnFocus}; after Shift+Tab: ${openAfterLeaving}.`);
});

test('3 Search + Queue', widths.phone, 'tapping Search or entering a query reveals results', async page => {
  await search(page).fill('Harbor');
  await openQueue(page, widths.phone[0]);
  await search(page).tap();
  const results = section(page).getByRole('heading', { name: 'Search results', exact: true });
  if (await showQueue(page)) {
    await search(page).press('End');
    await search(page).press('Backspace');
  }
  check(!(await showQueue(page)) && await results.isVisible(), 'Deliberate Search interaction did not reveal results.');
  check(await playNext(page, 'Harbor (Live)').isVisible(), 'Deliberate Search did not reveal the Harbor (Live) result.');
});

test('3 Search + Queue', widths.phone, 'empty Queue Find a song opens and focuses Search', async page => {
  await emptyQueue(page, widths.phone[0]);
  await exactButton(article(page), 'Find a song').tap();
  check(!(await showQueue(page)) && await focusIs(search(page)) && await section(page).isVisible(),
    'Find a song did not close Queue and focus Search.');
});

function goldenOpen(page) {
  return exactButton(section(page), 'Open Golden Hour');
}

async function goldenPlay(page) {
  const play = exactButton(section(page), /^play\s+(?:the\s+)?(?:playlist\s+)?golden hour(?:\s+playlist)?$/i);
  check(await play.count() === 1 && await play.isVisible(), 'Home does not have a distinct, visible Play Golden Hour button.');
  return play;
}

for (const viewport of [widths.desktop, widths.phone]) {
  test('4 Home', viewport, 'empty history says Start here and advancing says In rotation', async page => {
    const home = section(page);
    const initial = await home.getByRole('heading', { level: 2 }).allTextContents();
    equal((await state(page)).history, 0, 'Fresh demo should have no history');
    await exactButton(footer(page), 'Next').click();
    check((await state(page)).history >= 1, 'Next did not create listening history.');
    const afterward = await home.getByRole('heading', { level: 2 }).allTextContents();
    check(initial.includes('Start here') && !initial.includes('In rotation')
      && afterward.includes('In rotation') && !afterward.includes('Start here'),
    `Home headings before advance: ${JSON.stringify(initial)}; after advance: ${JSON.stringify(afterward)}.`);
  });

  test('4 Home', viewport, 'Golden Hour has a separate round Play button at least 44x44px', async page => {
    const play = await goldenPlay(page);
    check(await goldenOpen(page).isVisible(), 'Golden Hour banner open control is missing.');
    const box = await play.boundingBox();
    const separate = await play.evaluate(el => !el.closest('[aria-label="Open Golden Hour"]') &&
      !el.querySelector('[aria-label="Open Golden Hour"]'));
    const round = await play.evaluate(el => {
      const style = getComputedStyle(el);
      const shortEdge = Math.min(el.offsetWidth, el.offsetHeight);
      return ['borderTopLeftRadius', 'borderTopRightRadius', 'borderBottomLeftRadius', 'borderBottomRightRadius']
        .every(corner => {
          const radius = style[corner];
          return radius.endsWith('%') ? Number.parseFloat(radius) >= 50 : Number.parseFloat(radius) >= shortEdge / 2 - 1;
        });
    });
    check(box?.width >= 44 && box.height >= 44 && separate && round,
      `Golden Hour Play measured ${box?.width}x${box?.height}px; separate: ${separate}; round: ${round}.`);
  });

  test('4 Home', viewport, 'Golden Hour banner opens the playlist without playing', async page => {
    const before = await state(page);
    await goldenOpen(page).click();
    check(await section(page).getByRole('heading', { name: 'Golden Hour', exact: true }).isVisible(),
      'Banner did not open Golden Hour.');
    const after = await state(page);
    equal([after.playing, after.currentKey], [false, before.currentKey], 'Opening the playlist must leave playback paused on its current occurrence');
  });

  test('4 Home', viewport, 'nonempty Golden Hour Play supports Cancel and Start instead', async page => {
    // Begin with a different source so starting Golden Hour actually has to change it.
    await exactButton(section(page), 'Open Night Drive').click();
    await exactButton(section(page), 'Play playlist').click();
    await exactButton(choice(page), 'Start instead').click();
    await goHome(page);
    await playNext(page, 'Harbor (Live)').click();
    const before = await state(page);
    equal(before.source, 'Night Drive', 'Setup source');
    await (await goldenPlay(page)).click();
    check(await choice(page).getByRole('heading', { name: 'Keep your queue?', exact: true }).isVisible(),
      'Golden Hour Play with a nonempty queue omitted the queue prompt.');
    await exactButton(choice(page), 'Cancel').click();
    const canceled = await state(page);
    equal([canceled.queue, canceled.currentKey, canceled.source], [before.queue, before.currentKey, before.source],
      'Cancel should preserve the queue, current occurrence and source');
    await goHome(page);
    await (await goldenPlay(page)).click();
    await exactButton(choice(page), 'Start instead').click();
    const started = await state(page);
    equal([started.source, started.current, started.playing], ['Golden Hour', 'Low Tide', true],
      'Start instead should switch to Golden Hour and start Low Tide');
    equal(started.queue.filter(entry => entry.pick), before.queue.filter(entry => entry.pick),
      'Start instead should preserve the original personal pick IDs and ordering');
  });

  test('4 Home', viewport, 'empty Golden Hour Play starts without a queue prompt', async page => {
    await emptyQueue(page, viewport[0]);
    await goHome(page);
    await (await goldenPlay(page)).click();
    check(!(await choice(page).isVisible()), 'Golden Hour opened the queue prompt with an empty queue.');
    const after = await state(page);
    equal([after.playing, after.current, after.source], [true, 'Low Tide', 'Golden Hour'],
      'Empty-queue Play should begin Golden Hour immediately');
  });

  test('5 Demo disclosure', viewport, 'computed button name speaks all three facts and its action', async page => {
    const flag = page.locator('.demoFlag');
    const expectedName = /^(?=[\s\S]*Silent demo)(?=[\s\S]*Fictional songs)(?=[\s\S]*Resets on reload)(?=[\s\S]*(?:open|show|details|playback examples))[\s\S]+$/i;
    const snapshot = (await flag.ariaSnapshot()).trim();
    check(await flag.and(page.getByRole('button', { name: expectedName })).count() === 1,
      `Computed demo button name was ${snapshot}; it must include Silent demo, Fictional songs, Resets on reload, and its action.`);
    await flag.click();
    check(await page.getByRole('dialog', { name: 'Playback examples' }).isVisible(),
      'The demo disclosure did not open Playback examples.');
  });
}

test('6 Feedback + markup', widths.desktop, 'removal Undo names Harbor (Live) in full', async page => {
  await playNext(page, 'Harbor (Live)').click();
  await page.locator('#editQ').click();
  await exactButton(row(page, 'Harbor (Live)'), /^Remove Harbor \(Live\) at position /).click();
  const message = await clickUndo(page);
  check(message.includes('Harbor (Live) is back in Up next.'),
    `Removal Undo said ${JSON.stringify(message)}.`);
  equal((await state(page)).queue[0].name, 'Harbor (Live)', 'Removal Undo should restore Harbor (Live)');
});

const feedbackCases = [
  ['move', 'Blue Hour', async page => {
    await page.locator('#editQ').click();
    await exactButton(row(page, 'Blue Hour'), /^Move down Blue Hour at position /).click();
  }],
  ['Play next', 'Harbor (Live)', page => playNext(page, 'Harbor (Live)').click()],
  ['jump', 'Northbound', page => exactButton(row(page, 'Northbound'), /^Jump to Northbound at position /).click()],
  ['playlist addition', 'Night Drive', async page => {
    await exactButton(section(page), 'Open Night Drive').click();
    await exactButton(section(page), 'Play playlist').click();
    await exactButton(choice(page), 'Add all').click();
  }],
  ['playlist start', 'Night Drive', async page => {
    await exactButton(section(page), 'Open Night Drive').click();
    await exactButton(section(page), 'Play playlist').click();
    await exactButton(choice(page), 'Start instead').click();
  }],
];
for (const [action, name, arrange] of feedbackCases) {
  test('6 Feedback + markup', widths.desktop, `${action} Undo names ${name}`, async page => {
    await arrange(page);
    const message = await clickUndo(page);
    check(message.includes(name), `${action} Undo said ${JSON.stringify(message)}; expected ${name}.`);
  });
}

test('6 Feedback + markup', widths.desktop, 'transport, reorder and Queue icons share accessible hover and keyboard hints', async page => {
  await playNext(page, 'Harbor (Live)').click();
  await page.locator('#editQ').click();
  const icons = page.locator('footer button, article button:not(.find), #notice button, section button.next');
  const issues = [];
  const hint = page.locator('#hint');
  const hintShown = async tip => await hint.isVisible() && (await hint.textContent()).trim() === tip;
  for (const [index, button] of (await icons.all()).entries()) {
    if (!(await button.isVisible())) continue;
    const attrs = await button.evaluate(el => ({
      tip: el.dataset.tip?.trim(), native: el.hasAttribute('title'),
      label: el.getAttribute('aria-label')?.trim(), disabled: el.matches(':disabled'),
    }));
    const label = attrs.label || `unlabeled icon ${index + 1}`;
    if (!attrs.label || await button.and(exactButton(page, label)).count() === 0) issues.push(`${label} lacks a spoken aria-label`);
    if (!attrs.tip) issues.push(`${label} lacks data-tip`);
    if (attrs.native) issues.push(`${label} has title`);
    if (!attrs.tip || attrs.disabled) continue;
    await button.hover();
    if (!(await hintShown(attrs.tip))) issues.push(`${label} did not show #hint on hover`);
    await page.mouse.move(1, 1);
    await button.focus();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Tab');
    const keyboardFocus = await button.evaluate(el => el === document.activeElement && el.matches(':focus-visible'));
    if (!keyboardFocus || !(await hintShown(attrs.tip))) issues.push(`${label} did not show #hint on keyboard focus`);
  }
  check(issues.length === 0, issues.join('; ') + '.');
});

test('6 Feedback + markup', widths.desktop, 'a nonempty Content-Security-Policy meta is in head', async page => {
  const policies = await page.locator('head meta[http-equiv="Content-Security-Policy" i]').evaluateAll(
    nodes => nodes.map(node => node.content.trim()).filter(Boolean));
  check(policies.length > 0, 'No nonempty Content-Security-Policy meta was found in <head>.');
});

test('6 Feedback + markup', widths.desktop, 'hostile title is literal in text and computed accessible names', async page => {
  const payload = '<img src=x onerror="window.__xss=1"> & "quotes"';
  await page.evaluate(payload => {
    songs[2][0] = payload;
    draw();
  }, payload);
  // An invalid relative image request completes locally and any error callback fires
  // before the assertion. No receiver outside the isolated test origin is reachable.
  await page.waitForLoadState('networkidle');
  const result = await section(page).evaluate((el, expected) => ({
    literalText: [...el.querySelectorAll('.name b')].some(node => node.textContent === expected),
    injectedMarkup: el.querySelectorAll('img[onerror][src="x"]').length,
    markerUnset: typeof window.__xss === 'undefined',
  }), payload);
  const playLiteral = await exactButton(section(page), `Play ${payload}`).count();
  const queueLiteral = await exactButton(section(page), `Play ${payload} next`).count();
  check(result.literalText && result.injectedMarkup === 0 && result.markerUnset && playLiteral === 1 && queueLiteral === 1,
    `Literal DOM text: ${result.literalText}; injected image nodes: ${result.injectedMarkup}; error marker unset: ${result.markerUnset}; exact Play and Play next accessible names: ${playLiteral}, ${queueLiteral}.`);
});

async function harborWalkthrough(page, width, input) {
  const start = await state(page);
  equal([start.current, start.playing, start.source, start.queue.length], ['Low Tide', false, 'Golden Hour', 4],
    'Walkthrough should begin with Low Tide paused and four Golden Hour tracks queued');
  check(start.queue.every(entry => !entry.pick), 'Walkthrough should start with no personal picks.');
  if (input === 'keyboard') {
    await tabTo(page, '#query');
    await page.keyboard.type('Harbor');
    await tabTo(page, 'section button[aria-label="Play Harbor (Live) next"]');
    await page.keyboard.press('Enter');
  } else {
    if (input === 'touch') await search(page).tap();
    await search(page).fill('Harbor');
    const add = playNext(page, 'Harbor (Live)');
    if (input === 'touch') await add.tap();
    else await add.click();
  }
  const added = await state(page);
  equal([added.currentKey, added.playing, added.elapsed, added.queue.length], [start.currentKey, false, 0, 5],
    'Adding Harbor (Live) should keep Low Tide paused at 0 and raise the count from 4 to 5');
  equal(added.queue.slice(0, 2).map(entry => [entry.name, entry.pick]), [['Harbor (Live)', true], ['Blue Hour', false]],
    'One Harbor (Live) pick should precede Blue Hour');
  equal(added.queue.filter(entry => entry.pick).length, 1, 'Personal picks count');
  check(await section(page).getByRole('heading', { name: 'Search results', exact: true }).isVisible()
    && await search(page).inputValue() === 'Harbor', 'Search results or the Harbor query disappeared after Play next.');
  const counter = width <= 720 ? page.locator('.dock [data-tab="7"]') : article(page).locator('.total');
  if (width <= 720) {
    check(await counter.and(page.getByRole('button', { name: 'Queue, 5 songs', exact: true })).count() === 1,
      'Queue tab did not expose the spoken count of 5 songs.');
  } else {
    equal((await counter.innerText()).trim(), '5', 'Visible Queue count');
  }
  const play = exactButton(section(page), 'Play Harbor (Live)');
  if (input === 'keyboard') {
    await tabTo(page, 'section button[aria-label="Play Harbor (Live)"]');
    await page.keyboard.press('Enter');
  } else if (input === 'touch') await play.tap();
  else await play.click();
  const consumed = await state(page);
  equal([consumed.currentKey, consumed.playing, consumed.queue.map(entry => entry.key)],
    [added.queue[0].key, true, start.queue.map(entry => entry.key)],
    'Playing the Harbor (Live) pick should consume that occurrence without disturbing the four queued entries');
}

for (const viewport of viewports) {
  const [width, height] = viewport;
  test('7 Layout', viewport, 'Home and available Queue have no horizontal overflow', async page => {
    function measure() {
      return { viewport: innerWidth, root: document.documentElement.scrollWidth };
    }
    const home = await page.evaluate(measure);
    await openQueue(page, width);
    const queue = await page.evaluate(measure);
    check(home.viewport === width && queue.viewport === width && home.root <= width && queue.root <= width,
      `Expected ${width}px viewport. Home layout ${home.root}/${home.viewport}px; Queue layout ${queue.root}/${queue.viewport}px.`);
  });

  test('7 Layout', viewport, 'player, safe areas and dock stay in their viewport bands', async page => {
    const dockExpected = width <= 960;
    const insets = dockExpected ? { top: 12, bottom: 16, left: 6, right: 6 } : { top: 0, bottom: 0, left: 0, right: 0 };
    const session = await page.context().newCDPSession(page);
    await session.send('Emulation.setSafeAreaInsetsOverride', { insets });
    const geo = await page.evaluate(() => {
      const box = selector => {
        const { x, y, right, bottom, width, height } = document.querySelector(selector).getBoundingClientRect();
        return { x, y, right, bottom, width, height };
      };
      const probe = document.createElement('div');
      probe.style.paddingTop = 'env(safe-area-inset-top)';
      probe.style.paddingBottom = 'env(safe-area-inset-bottom)';
      document.body.append(probe);
      const { paddingTop, paddingBottom } = getComputedStyle(probe);
      probe.remove();
      return {
        activeInsets: [parseFloat(paddingTop), parseFloat(paddingBottom)],
        footer: box('footer'), dock: box('.dock'), main: box('main'), query: box('#query'),
        nav: [...document.querySelectorAll('.dock button')].filter(el => el.checkVisibility())
          .map(el => {
            const r = el.getBoundingClientRect();
            return { x: r.x, right: r.right, bottom: r.bottom };
          }),
      };
    });
    equal(geo.activeInsets, [insets.top, insets.bottom], 'Chromium should apply the requested synthetic insets');
    const issues = [];
    const near = (a, b) => Math.abs(a - b) <= 1;
    if (geo.query.y < insets.top - 1) issues.push(`Search starts at y=${geo.query.y}px inside the ${insets.top}px top inset`);
    if (geo.footer.y + 1 < geo.main.bottom || geo.footer.x < -1 || geo.footer.right > width + 1) {
      issues.push('player does not stay below main and within the viewport');
    }
    if (dockExpected) {
      if (!near(geo.dock.bottom, height) || !near(geo.footer.bottom, geo.dock.y)) {
        issues.push(`player bottom ${geo.footer.bottom}px and dock ${geo.dock.y}–${geo.dock.bottom}px do not meet inside ${height}px`);
      }
      if (!geo.nav.length || geo.nav.some(el => el.bottom > height - insets.bottom + 1
          || el.x < insets.left - 1 || el.right > width - insets.right + 1)) {
        issues.push('dock buttons cross the synthetic bottom or side safe areas');
      }
    } else if (geo.dock.height !== 0 || !near(geo.footer.bottom, height)) {
      issues.push(`desktop dock height is ${geo.dock.height}px and player bottom is ${geo.footer.bottom}px in ${height}px`);
    }
    check(issues.length === 0, issues.join('; ') + '.');
  });

  const input = width <= 720 ? 'touch' : 'mouse';
  test('7 Harbor walkthrough', viewport, `${input} queues Harbor (Live) and consumes the same occurrence`,
    page => harborWalkthrough(page, width, input));
}

test('7 Harbor walkthrough', widths.phone, 'keyboard queues Harbor (Live) and consumes the same occurrence',
  page => harborWalkthrough(page, widths.phone[0], 'keyboard'));

test('7 Queue walkthrough', widths.desktop, 'duplicate removal Undo restores only the removed occurrence', async page => {
  const add = playNext(page, 'Harbor (Live)');
  await add.click();
  await add.click();
  const before = (await state(page)).queue;
  check(before[0].key !== before[1].key && before[0].name === before[1].name,
    'Duplicate setup should have two distinct occurrences of Harbor (Live).');
  await page.locator('#editQ').click();
  await exactButton(row(page, 'Harbor (Live)'), 'Remove Harbor (Live) at position 1').click();
  equal((await state(page)).queue, before.slice(1), 'Removing one duplicate should leave the other occurrence');
  await clickUndo(page);
  equal((await state(page)).queue, before, 'Undo should restore only the removed occurrence in its original place');
});

test('7 Queue walkthrough', widths.desktop, 'Undo after a removed entry’s neighbor plays keeps that neighbor consumed', async page => {
  const add = playNext(page, 'Harbor (Live)');
  await add.click();
  await add.click();
  const before = (await state(page)).queue;
  await page.locator('#editQ').click();
  await exactButton(row(page, 'Harbor (Live)'), 'Remove Harbor (Live) at position 1').click();
  await exactButton(footer(page), 'Next').click();
  const afterNext = await state(page);
  equal(afterNext.currentKey, before[1].key, 'Next should play the remaining duplicate');
  await clickUndo(page);
  const afterUndo = await state(page);
  equal(afterUndo.queue, [before[0], ...before.slice(2)], 'Undo after a neighbor plays should restore only the removed pick');
  equal([afterUndo.currentKey, afterUndo.playing, afterUndo.elapsed],
    [afterNext.currentKey, afterNext.playing, afterNext.elapsed], 'Undo should preserve current playback');
});

test('7 Queue walkthrough', widths.desktop, 'Previous while paused and playlist Undo restore Golden Hour without stray In Orbit', async page => {
  await playNext(page, 'Harbor (Live)').click();
  const original = await state(page);
  await exactButton(section(page), 'Open Night Drive').click();
  await exactButton(section(page), 'Play playlist').click();
  await exactButton(choice(page), 'Start instead').click();
  await exactButton(footer(page), 'Pause simulation').click();
  await exactButton(footer(page), 'Previous').click();
  const previous = await state(page);
  equal([previous.currentKey, previous.playing], [original.currentKey, false], 'Previous should return to Low Tide paused');
  await clickUndo(page);
  const undone = await state(page);
  equal(undone.source, 'Golden Hour', 'Playlist Undo restores the source');
  equal(undone.queue.filter(item => item.pick), original.queue.filter(item => item.pick), 'Playlist Undo preserves personal picks');
  const pending = undone.queue.map(item => item.name);
  check(!pending.includes('In Orbit'), `In Orbit remained queued after playlist Undo: ${pending.join(', ')}.`);
  equal(undone.queue, original.queue, 'Playlist Undo restores the original upcoming order');
});

test('7 Queue walkthrough', widths.desktop, 'jump Undo restores skipped entries and leaves playback intact', async page => {
  const initial = await state(page);
  await exactButton(row(page, 'Northbound'), /^Jump to Northbound at position /).click();
  await exactButton(footer(page), 'Pause simulation').click();
  await exactButton(footer(page), 'Expand player').click();
  await page.locator('#stageSeek').press('ArrowRight');
  await exactButton(page.locator('#stage'), 'Close player').click();
  const beforeUndo = await state(page);
  check(beforeUndo.elapsed > 0 && !beforeUndo.playing, 'Jump setup must be paused at a nonzero position.');
  await clickUndo(page);
  const afterUndo = await state(page);
  equal(afterUndo.queue, [initial.queue[0], ...initial.queue.slice(2)], 'Jump Undo restores skipped entries only');
  equal([afterUndo.currentKey, afterUndo.playing, afterUndo.elapsed],
    [beforeUndo.currentKey, beforeUndo.playing, beforeUndo.elapsed], 'Jump Undo leaves current playback intact');
});

test('7 Queue walkthrough', widths.desktop, 'six effective edits leave exactly five Undo steps', async page => {
  const add = playNext(page, 'Harbor (Live)');
  for (let i = 0; i < 6; i++) await add.click();
  const edited = (await state(page)).queue;
  const queueUndo = article(page).locator('.undo');
  for (let i = 1; i <= 5; i++) {
    await queueUndo.click();
    equal((await state(page)).queue, edited.slice(i), `Undo step ${i} should reverse only its occurrence`);
  }
  check(await queueUndo.isDisabled(), 'A sixth Undo remains after reversing the five retained edits.');
});

test('7 Queue walkthrough', widths.desktop, 'end-of-track consumes the pick and the expired notice leaves it consumed', async page => {
  await exactButton(footer(page), 'Play simulation').click();
  await playNext(page, 'Harbor (Live)').click();
  const queued = (await state(page)).queue;
  await exactButton(footer(page), 'Expand player').click();
  const slider = page.locator('#stageSeek');
  await slider.press('End');
  await slider.press('ArrowLeft');
  await exactButton(page.locator('#stage'), 'Close player').click();
  await page.clock.runFor(1000);
  const advanced = await state(page);
  equal(advanced.currentKey, queued[0].key, 'Track end should consume that exact queued occurrence');
  await clickUndo(page);
  equal((await state(page)).queue, queued.slice(1), 'Expired edit after track end must leave the played pick consumed');
  await playNext(page, 'Harbor (Live)').click();
  const beforeTimeout = (await state(page)).queue;
  await page.clock.runFor(5100);
  check(!await exactButton(notice(page), /^Undo\b/i).isVisible(), 'Notification Undo is still visible after five seconds.');
  equal((await state(page)).queue, beforeTimeout, 'Notification expiry alone should leave upcoming entries intact');
});

test('7 Queue walkthrough', widths.desktop, 'a reload resets the demo session', async page => {
  await playNext(page, 'Harbor (Live)').click();
  await exactButton(footer(page), 'Next').click();
  await page.reload({ waitUntil: 'load' });
  const reset = await state(page);
  equal([reset.current, reset.playing, reset.elapsed, reset.queue.length, reset.history], ['Low Tide', false, 0, 4, 0],
    'Reload should restore the initial fictional session');
  check(reset.queue.every(item => !item.pick), 'Reload kept a personal pick.');
});

function printable(error) {
  if (error instanceof CheckFailure) return error.message;
  return (error.message || String(error)).split('\n')
    .map(line => line.trim()).filter(Boolean).slice(0, 5).join(' | ');
}

async function main(args) {
  if (args.length === 1 && ['-h', '--help'].includes(args[0])) {
    console.log(usage);
    console.log('--strict ignores tests/ui-known-failures.json: every failing check fails the run.');
    console.log('Exit 0: all checks pass (or only known failures remain). Exit 1: acceptance failures. Exit 2: harness setup or usage failed.');
    return;
  }
  const options = argumentsFor(args);
  const target = await realpath(options.target);
  const html = await readFile(target);
  const known = options.strict ? null : await loadKnownFailures();
  const { chromium } = await import('playwright').catch(error => {
    if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
    throw new Error('Run npm ci at the repository root.');
  });
  const executablePath = await chromiumPath(chromium);
  const temp = await mkdtemp(join(tmpdir(), 'banana-ui-'));
  let site;
  let browser;
  try {
    // Keep Playwright-created browser profiles and temporary artifacts in one disposable temp folder.
    process.env.TMPDIR = process.env.TMP = process.env.TEMP = temp;
    site = await serve(target, html);
    browser = await chromium.launch({ executablePath, headless: true });
    console.log(`Target: ${target}`);
    console.log(`SHA-256: ${createHash('sha256').update(html).digest('hex')}`);
    console.log(`Chromium: ${browser.version()}`);
    const smoke = await makePage(browser, site, widths.desktop);
    try {
      const initial = await state(smoke.page);
      check(!smoke.errors.length, smoke.errors.join('; '));
      equal([initial.current, initial.playing, initial.queue.length], ['Low Tide', false, 4], 'Initial demo state');
    } finally {
      await smoke.context.close();
    }
    let pass = 0;
    let fail = 0;
    let knownFail = 0;
    let stale = 0;
    let newFail = 0;
    const seen = new Set();
    for (const entry of checks) {
      let run;
      seen.add(entry.name);
      const listed = known?.has(entry.name) ?? false;
      try {
        run = await makePage(browser, site, entry.viewport);
        await entry.run(run.page);
        check(!run.errors.length, `Page errors: ${run.errors.join('; ')}`);
        if (listed) {
          console.log(`STALE ${entry.name}: passes now; remove it from tests/ui-known-failures.json`);
          stale++;
        } else {
          console.log(`PASS ${entry.name}`);
        }
        pass++;
      } catch (error) {
        if (listed) {
          console.log(`KNOWN-FAIL ${entry.name}: ${printable(error)}`);
          knownFail++;
        } else {
          console.log(`FAIL ${entry.name}: ${printable(error)}`);
          newFail++;
        }
        fail++;
      } finally {
        await run?.context.close();
      }
    }
    console.log(`Summary: ${pass} PASS, ${fail} FAIL, ${checks.length} total.`);
    if (known) {
      let unknown = 0;
      for (const name of known) {
        if (!seen.has(name)) {
          console.log(`UNKNOWN ${name}`);
          unknown++;
        }
      }
      console.log(`Ratchet: ${knownFail} known, ${stale} stale, ${unknown} unknown, ${newFail} new failures.`);
      if (newFail || stale || unknown) process.exitCode = 1;
    } else if (fail) {
      process.exitCode = 1;
    }
  } finally {
    await browser?.close();
    site?.server.close();
    const cleanupDir = await realpath(temp);
    if (dirname(cleanupDir) === await realpath(tmpdir())) {
      await rm(cleanupDir, { recursive: true, force: true, maxRetries: 5 });
    }
  }
}

main(process.argv.slice(2)).catch(error => {
  console.error(`Harness setup failed: ${printable(error)}`);
  process.exitCode = 2;
});
