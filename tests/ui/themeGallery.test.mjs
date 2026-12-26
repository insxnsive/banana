// The theme gallery under Appearance: nothing is asked for before it is opened, and an install or remove is asked once.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { installEnv } from './env.mjs';

const env = installEnv();
document.documentElement.style = { setProperty() {}, removeProperty() {} };
const { cleanGallery, galleryGroup, previewSvg } = await import('../../ui/js/logic/themeGallery.js');
const { galleryButton, galleryHtml, toggleGallery, installTheme, onThemeGallery, openGallery, removeTheme } = await import('../../ui/js/themeGallery.js');
const { sectionHtml } = await import('../../ui/js/views/settings.js');
const { bindKit } = await import('../../ui/js/views/settingsKit.js');
const { store } = await import('../../ui/js/state.js');

const preview = { bg: '#001020', side: '#001828', bar: '#001828', card: '#102030', text: '#f0f0f0', text2: '#a0a0a0', accent: '#5fd3c4' };
const sea = (state, extra = {}) => ({ id: 'sea', name: 'Sea', author: 'Someone', state, preview, ...extra });
const list = (themes, extra = {}) => ({ status: 'ready', themes, ...extra });
const asked = () => env.take().filter(([op]) => /Theme(Gallery)?$/.test(op));
const html = (g, busy = null) => galleryGroup(cleanGallery(g), busy);

test('a switched off gallery is not in Settings, and nothing is asked for by looking at Appearance', () => {
 env.take();
 assert.equal(galleryHtml(), '');
 assert.equal(galleryButton(), '');
 assert.doesNotMatch(sectionHtml('appearance'), /Theme gallery|themeGallery/);
 assert.match(galleryButton(true), /data-act="themeGallery" aria-label="Browse more color themes" data-tip aria-expanded="false"/);
 assert.equal(galleryHtml(true), '', 'closed until it is asked for');
 assert.deepEqual(asked(), []);
});

test('each theme gets the buttons of its state', () => {
 const acts = state => [...html(list([sea(state)])).matchAll(/data-(?:act="|ask=")(\w+)/g)].map(m => m[1]);
 assert.deepEqual(acts('available'), ['installTheme']);
 assert.deepEqual(acts('installed'), ['removeTheme']);
 assert.deepEqual(acts('update'), ['installTheme', 'removeTheme']);
 for (const state of ['own', 'broken', 'newer']) assert.deepEqual(acts(state), []);
 assert.match(html(list([sea('broken')])), /Can&#39;t be used/);
 assert.match(html(list([sea('own')])), /In your themes folder/);
 assert.match(html({ status: 'unreachable', themes: [sea('installed')] }), /aria-label="Try again"[\s\S]*aria-label="Installed"/);
 assert.match(html(list([])), /No themes yet/);
});

test('text from a theme stays text, and a picture takes only hex colors', () => {
 const out = html(list([sea('available', { name: '<img src=x>', author: '"><b>' })]));
 assert.doesNotMatch(out, /<img|<b>/);
 assert.equal(cleanGallery(list([sea('available', { preview: { ...preview, accent: 'url(x)' } })])).themes[0].preview, null);
 assert.match(previewSvg(null), /none/);
 assert.deepEqual(cleanGallery(list([sea('available', { id: '../up' }), sea('nonsense')])).themes, []);
 for (const bad of [null, 'x', {}, { status: 'odd', themes: [] }, { status: 'ready' }]) assert.equal(cleanGallery(bad), null);
});

test('one install or remove at a time, and removing the theme in use goes back to Banana', () => {
 openGallery();
 assert.deepEqual(asked().map(([op]) => op), ['requestThemeGallery']);
 onThemeGallery(list([sea('available')]));
 assert.equal(installTheme('sea'), true);
 assert.equal(installTheme('sea'), false);
 assert.equal(removeTheme('gone'), false);
 assert.deepEqual(asked(), [['installTheme', { id: 'sea' }]]);
 assert.match(galleryHtml(true), /aria-label="Installing Sea"/);
 // A list that is not the answer changes nothing about what is on its way.
 onThemeGallery(list([sea('available')]));
 assert.match(galleryHtml(true), /aria-label="Installing Sea"/);
 onThemeGallery(list([sea('installed')], { answered: { id: 'sea' } }));
 assert.match(galleryHtml(true), /aria-label="Installed"/);

 store.settings.themePack = 'sea';
 assert.equal(removeTheme('sea'), true);
 onThemeGallery(list([sea('installed')], { answered: { id: 'sea', problem: 'notWritten' } }));
 assert.equal(store.settings.themePack, 'sea');
 assert.match(galleryHtml(true), /Windows would not change the themes folder/);
 removeTheme('sea');
 onThemeGallery(list([sea('available')], { answered: { id: 'sea' } }));
 assert.equal(store.settings.themePack, '');
});

test('the pressed button stays while its work runs, then hands the keyboard to the next one of its theme', () => {
 const at = (act, gid) => ({ dataset: { act, ...(gid && { gid }) }, closest: () => ({}) });
 const real = document.querySelector, settings = real.call(document, '#settings'), wasOpen = settings.open, find = settings.querySelector;
 let focused = [], there = [];
 document.querySelector = sel => {
  if (sel === '#setPanel') return { focus: () => focused.push('panel') };
  if (!sel.startsWith('#settings .sbody ')) return real.call(document, sel);
  const found = there.find(s => sel.endsWith(s));
  return found ? { focus: () => focused.push(found) } : null;
 };
 const step = (from, on, act) => { document.activeElement = from; there = on; focused = []; act(); return focused; };
 try {
  settings.open = true; settings.querySelector = () => ({ scrollTop: 0 });
  const gid = '[data-gid="sea"]', install = '[data-act="installTheme"]' + gid, remove = '[data-act="removeTheme"]' + gid;
  onThemeGallery(list([sea('available')]));
  assert.deepEqual(step(at('installTheme', 'sea'), [install], () => installTheme('sea')), [install]);
  assert.match(galleryHtml(true), /data-act="installTheme" data-gid="sea" aria-label="Installing Sea" data-tip aria-disabled="true"/);
  // Installed: the button is gone, and Remove of the same theme takes its place.
  assert.deepEqual(step(at('installTheme', 'sea'), [gid], () => onThemeGallery(list([sea('installed')], { answered: { id: 'sea' } }))), [gid]);
  assert.deepEqual(step(at('removeTheme', 'sea'), [remove], () => removeTheme('sea')), [remove]);
  assert.match(galleryHtml(true), /data-act="removeTheme" data-gid="sea" aria-label="Removing Sea" data-tip aria-disabled="true"/);
  onThemeGallery(list([sea('available')], { answered: { id: 'sea' } }));
  // Browse waits in its place too and asks once.
  assert.deepEqual(step(at('themeGallery'), ['[data-act="themeGallery"]'], openGallery), ['[data-act="themeGallery"]']);
  assert.match(galleryButton(true), /class="kib bare working" data-act="themeGallery"[^>]*aria-disabled="true"/);
  asked();
  assert.equal(openGallery(), false);
  assert.deepEqual(asked(), []);
  const group = '[aria-label="Theme gallery"]';
  assert.deepEqual(step(at('retryThemeGallery'), [group], () => onThemeGallery(list([sea('available')]))), [group]);
  // A second press on the button closes the list, without asking for it.
  assert.equal(toggleGallery(), true);
  assert.equal(galleryHtml(true), '');
  assert.equal(toggleGallery(), true);
  assert.deepEqual(asked().map(([op]) => op), ['requestThemeGallery']);
  onThemeGallery(list([sea('available')]));
  // A removed theme that the gallery doesn't list has no row left: the list takes the keyboard.
  onThemeGallery(list([sea('installed')], { status: 'unreachable' }));
  step(at('removeTheme', 'sea'), [remove], () => removeTheme('sea'));
  assert.deepEqual(step(at('removeTheme', 'sea'), [group], () => onThemeGallery(list([], { status: 'unreachable', answered: { id: 'sea' } }))), [group]);
  // With the list gone too, the panel takes it.
  assert.deepEqual(step(at('installTheme', 'sea'), [], () => onThemeGallery(list([]))), ['panel']);
 } finally { document.querySelector = real; document.activeElement = null; settings.open = wasOpen; settings.querySelector = find; }
});

test('Remove asks first: the first press only turns the button into its word, Keep it and Esc take it back', () => {
 const heard = {}, dialog = { addEventListener(type, f) { (heard[type] ||= []).push(f); }, querySelector: () => null, querySelectorAll: () => [] };
 let drawn = 0;
 bindKit(dialog, { redraw: () => { drawn++; }, choose() {} });
 onThemeGallery(list([sea('installed')]));
 asked();
 const ask = () => /data-ask="([^"]+)"/.exec(galleryHtml(true))?.[1].replace(/&quot;/g, '"');
 // An element of the row, as the kit looks for it.
 const el = (selector, dataset = {}) => { const node = { dataset, closest: s => s === selector ? node : null }; return node; };
 const fire = (type, target, extra = {}) => { const e = { target, stopped: false, preventDefault() {}, stopPropagation() { this.stopped = true; }, ...extra }; for (const f of heard[type]) f(e); return e; };
 const press = () => fire('click', el('[data-ask]', { ask: ask() }));
 assert.equal(press().stopped, true, 'the press never reaches the action');
 assert.ok(drawn);
 assert.match(galleryHtml(true), /class="go" data-act="removeTheme" data-gid="sea" data-asked="1">Remove<\/button><button type="button" class="no" data-kit="keep" aria-label="Keep it"/);
 fire('click', el('[data-kit="keep"]'));
 assert.ok(ask(), 'back to the round button');
 press();
 assert.equal(fire('keydown', el(''), { key: 'Escape' }).stopped, true, 'Esc takes it back and leaves Settings open');
 assert.ok(ask());
 press();
 assert.equal(fire('click', el('.kask .go')).stopped, false, 'the word lets the press through to the action');
 assert.ok(ask());
 assert.deepEqual(asked(), []);
});
