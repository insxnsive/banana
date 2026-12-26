/* Settings > Accounts: the Banana account, the music services and their add-ons, and the service songs play from. */
import {addonRowsHtml, canProviderSearch, servicePlayable} from '../addons.js';
import {appleOn, appleSays} from '../apple.js';
import {hasOp} from '../host.js';
import {SERVICES, SERVICE_NAMES} from '../logic/playlists.js';
import {P, providerActionsAvailable} from '../providers.js';
import {PLAY_FROM, store} from '../state.js';
import {sources} from '../logic/searchSources.js';
import {esc} from '../ui/dom.js';
import {askHtml, btnHtml, card, ic, logo, row, segHtml, switchHtml, tileHtml} from './settingsKit.js';

const serviceRow = (id, {on = false, line = '', lineHtml, marks = [], control = ''}) => row({
 k: 'service-' + id, tile: true, leadHtml: tileHtml(SERVICE_NAMES[id], logo(id === 'apple' ? 'appleMusic' : id), {on}), name: SERVICE_NAMES[id], marks, line, lineHtml, status: true, control
});
const connectBtn = (id, disabled = false) => btnHtml('accountConnect', 'Connect ' + SERVICE_NAMES[id], 'plug', {data: {service: id}, disabled});
const disconnectBtn = (id, disabled = false) => askHtml('accountDisconnect', 'Disconnect ' + SERVICE_NAMES[id], 'Disconnect', 'unplug', {service: id}, {disabled});
const LATER = {kind: 'info', text: 'Coming later.'};

/* Apple Music's row says its status and problems on the second line, with the one button that helps. */
function appleRowHtml() {
 const a = appleSays(), said = [a.line, a.note].filter(Boolean);
 const lines = list => ({lineHtml: list.map(t => '<span>' + esc(t) + '</span>').join('')});
 if (a.state === 'connected') return serviceRow('apple', {on: true, ...lines(a.note ? [a.note] : []), control: disconnectBtn('apple', a.busy)});
 if (a.state === 'signedOut') {
  const wait = a.sent && a.note;
  return serviceRow('apple', {...lines(a.note ? [a.note] : []), control: wait ? btnHtml(null, 'Signing in', 'refresh-cw', {state: 'working'}) : connectBtn('apple')});
 }
 const retry = a.actions.find(x => x.act === 'appleRetry');
 const retryBtn = retry ? btnHtml('appleRetry', 'Retry', 'rotate-cw', {disabled: retry.disabled}) : '';
 // The player's files are missing or changed. Where Banana can look again (Retry), the button stays.
 if (a.reinstall) {
  const gone = a.line + '. Install Banana again.';
  return serviceRow('apple', {marks: [{kind: 'risk', text: gone}], ...lines([gone]), control: retryBtn});
 }
 const busy = a.state === 'starting' || a.state === 'recovering';
 return serviceRow('apple', {...lines(said), control: retryBtn || (busy ? btnHtml(null, a.line, 'refresh-cw', {state: 'working'}) : '')});
}

function serviceRowsHtml() {
 if (P.active) {
  return SERVICES.map(id => {
   const a = P.accounts[id] || {status: 'disconnected', account: ''};
   const off = !(providerActionsAvailable() || (id === 'apple' && appleOn()));
   if (a.status === 'connected') return serviceRow(id, {on: true, line: a.account, control: disconnectBtn(id, off)});
   if (a.status === 'syncFailed') return serviceRow(id, {line: 'Couldn\'t sync. Sign in again to bring your playlists back.', control: btnHtml('accountSignIn', 'Sign in again', 'log-in', {data: {service: id}, disabled: off})});
   return serviceRow(id, {marks: [off && LATER], control: connectBtn(id, off)});
  });
 }
 const rows = appleOn() ? [appleRowHtml()] : [];
 // With add-ons, Spotify and SoundCloud follow their add-on: Install, then Connect. Without them they wait for a later update.
 if (hasOp('installAddon')) rows.push(addonRowsHtml());
 else for (const id of ['spotify', 'soundcloud']) { const off = !hasOp('providerAction'); rows.push(serviceRow(id, {marks: [off && LATER], control: connectBtn(id, off)})); }
 return rows;
}

export const PLAY_FROM_NOTE = 'Preferred service when a song is on more than one.';
/* One choice of service for songs that search finds on more than one. It is the page's own setting, saved with the others, and
   search follows it at once. */
function playFromRow() {
 // Apple Music is listed only while Banana has it and its player's files are there and unchanged. Without it the choice sits
 // on the service songs really play from: the next one down the list.
 // A streaming add-on is listed only while it can play: installed, on, and signed in where it needs an account. SoundCloud
 // needs none: its sign-in is for the listener's own library. The saved choice is never rewritten for that; the choice
 // just sits on the first service left.
 const apple = appleOn() && !appleSays().reinstall;
 const shown = PLAY_FROM.filter(id => (id !== 'apple' || apple) && (id !== 'spotify' && id !== 'soundcloud' || servicePlayable(id) || id === 'soundcloud' && canProviderSearch(id)));
 const saved = PLAY_FROM.includes(store.settings.playFrom) ? store.settings.playFrom : PLAY_FROM[0];
 // With one choice left (this computer) there is nothing to pick, so the row is not drawn.
 if (shown.length < 2) return '';
 const cur = [saved, ...PLAY_FROM].find(id => shown.includes(id));
 const choices = shown.map(id => { const s = sources.find(x => x.id === id); return {v: id, name: s.name, html: '<svg width="17" height="17" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="' + s.logo + '"/></svg>'}; });
 return row({k: 'playFrom', cls: 'tiled', lead: 'list-music', name: 'Play songs from', marks: [{kind: 'info', text: PLAY_FROM_NOTE}], control: segHtml('playFrom', choices, {value: cur, desc: true})});
}

/* The Banana account is drawn by its own script (assets/account/account.js), only in builds that have accounts. It gets the
   shared parts from here, so its rows are drawn in the same pass as the rest of the window. */
const ACCOUNT_PARTS = {askHtml, btnHtml, card, esc, row, switchHtml, tileHtml, ic};
const accountCard = () => globalThis.window?.__bananaTopCard?.(ACCOUNT_PARTS) || '';

export const accountsHtml = () => accountCard() + card('Music services', [...serviceRowsHtml(), playFromRow()]);
