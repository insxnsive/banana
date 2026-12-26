import test from 'node:test';
import assert from 'node:assert/strict';
import {installEnv} from './env.mjs';

const env = installEnv({retried: true});
// The menu places itself in the window.
globalThis.innerWidth = 1000;
globalThis.innerHeight = 800;
const {
 ADDONS,
 addonNoticeText,
 addonRowsHtml,
 addonSignIn,
 addonSignOut,
 cancelUninstallAddon,
 checkAddonUpdates,
 confirmUninstallAddon,
 installAddon,
 onAddons,
 openAddonMore,
 openAddonSignIn,
 pickAddonMore,
 requestUninstallAddon,
 resetAddons,
 toggleAddon
} = await import('../../ui/js/addons.js');
const {onBridge} = await import('../../ui/js/host.js');
const {H} = await import('../../ui/js/state.js');
const {bandEnd, bandInput, closeSettings, eqDragging, openSettingsAt, sectionHtml, setSettingsTab} = await import('../../ui/js/views/settings.js');

const SC = 'soundcloud-web';
const SP = 'spotify-librespot';
const RISK_SC = 'Unofficial. Use at your own risk.';
const RISK_SP = 'Unofficial. Needs Premium. Use at your own risk.';

const soundcloud = (extra = {}) => ({
 id: SC, name: 'SoundCloud (unofficial)', version: '0.1.0', kind: 'provider', source: 'soundcloud', official: true,
 capabilities: ['search', 'play'], description: 'Searches and plays SoundCloud.', disclaimer: RISK_SC,
 homepage: 'https://example.com/sc', state: 'on', ...extra
});
const spotify = (extra = {}) => ({
 id: SP, name: 'Spotify (unofficial)', version: '0.1.0', kind: 'provider', source: 'spotify', official: true,
 capabilities: ['search', 'account', 'play'], disclaimer: RISK_SP, state: 'on', ...extra
});
const manual = (extra = {}) => ({
 id: 'my-addon', name: 'My add-on', version: '1.0.0', kind: 'provider', source: 'soundcloud', official: false,
 capabilities: ['search'], disclaimer: 'Mine.', state: 'on', ...extra
});

function show(addons, flags = {}) {
 resetAddons();
 onBridge({op: 'addons', payload: {addons, ...flags}});
 env.take();
 return sectionHtml('accounts');
}

// One row of the Accounts page, from its marker to the next row.
function rowOf(html, id) {
 const start = html.indexOf('data-addon-row="' + id + '"');
 assert.ok(start >= 0, 'no row for ' + id);
 const next = html.indexOf('<div class="krow', start);
 return html.slice(start, next < 0 ? undefined : next);
}

// Its round buttons in order: what each does (a question by the action it asks about, 'waiting' for one that turns) and its name.
const buttons = row => [...row.matchAll(/<button type="button" class="kib[^>]*>/g)].map(([b]) => [/data-act="(\w+)"/.exec(b)?.[1] || /data-ask="(\w+)\|/.exec(b)?.[1] || 'waiting', /aria-label="([^"]*)"/.exec(b)[1]]);
const statusOf = row => /class="ksm addonstate" role="status">([^<]*)</.exec(row)?.[1];
const MORE_SC = ['addonMore', 'More for SoundCloud'], MORE_SP = ['addonMore', 'More for Spotify'];
const markOf = row => /<button type="button" class="kmark w" aria-label="([^"]*)"/.exec(row)?.[1];
const connected = (row, name) => row.includes('aria-label="' + name + ', connected"');
const sentOps = () => env.take();

test('with nothing installed each service shows one Install button and no Connect', () => {
 const html = show([
  {id: SC, name: 'SoundCloud (unofficial)', source: 'soundcloud', official: true, state: 'available', disclaimer: RISK_SC},
  {id: SP, name: 'Spotify (unofficial)', source: 'spotify', official: true, state: 'available', disclaimer: RISK_SP}
 ]);
 for (const id of [SC, SP]) {
  const row = rowOf(html, id);
  assert.equal(statusOf(row), 'Not installed');
  assert.deepEqual(buttons(row), [['installAddon', id === SC ? 'Install SoundCloud' : 'Install Spotify']]);
  assert.match(row, /, not connected" data-tip data-say="Not connected"/);
 }
 assert.match(html, /class="kname"[^>]*>SoundCloud</);
 assert.match(html, /class="kname"[^>]*>Spotify</);
 assert.equal(markOf(rowOf(html, SC)), RISK_SC);
 assert.equal(markOf(rowOf(html, SP)), RISK_SP + ' Connecting also shows your Spotify library in Banana.');
 assert.doesNotMatch(html, /accountConnect|addonSignIn|"Connect /);
 // Nothing technical on the row, and no separate section.
 assert.doesNotMatch(html, /addonver|0\.1\.0|Searches and plays|example\.com|role="switch"|toggleAddon|<h3>Add-ons<\/h3>/);
 assert.doesNotMatch(html, /addonMore/);
 // Install sends the existing op for that add-on only.
 assert.equal(installAddon(SC), true);
 assert.deepEqual(sentOps(), [['installAddon', {id: SC}]]);
});

test('before the add-on list arrives the rows are there, with Install waiting', () => {
 resetAddons();
 const html = addonRowsHtml();
 for (const id of [SC, SP]) {
  const row = rowOf(html, id);
  assert.match(row, /data-act="installAddon" data-addon="[^"]+" aria-label="Install \w+" data-tip disabled>/);
 }
 assert.match(html, /Unofficial\. Use at your own risk\./);
 assert.match(html, /Unofficial\. Needs Premium\. Use at your own risk\./);
 assert.equal(installAddon(SC), false);
 assert.deepEqual(sentOps(), []);
});

test('installing shows a turning button that can not be pressed and one line saying what happens', () => {
 const html = show([soundcloud({state: 'installing'}), spotify({state: 'available'})]);
 const row = rowOf(html, SC);
 assert.equal(statusOf(row), 'Installing...');
 assert.deepEqual(buttons(row), [['waiting', 'Downloading and checking the add-on.']]);
 assert.match(row, /class="kib working"[^>]* disabled><svg class="spin"/);
 assert.equal(installAddon(SC), false);
 assert.deepEqual(sentOps(), []);
});

test('SoundCloud installed without an account says Installed and offers no Connect', () => {
 const html = show([soundcloud(), spotify({state: 'available'})]);
 const row = rowOf(html, SC);
 assert.equal(statusOf(row), 'Installed');
 assert.deepEqual(buttons(row).map(b => b[0]), ['addonMore']);
 assert.match(row, /Unofficial\. Use at your own risk\./);
 assert.doesNotMatch(row, /"Connect |Sign in|"Install /);
});

test('when the add-on later declares an account, Connect appears with no page change', () => {
 const html = show([soundcloud({capabilities: ['search', 'account', 'play'], account: {state: 'signedOut'}})]);
 const row = rowOf(html, SC);
 assert.equal(statusOf(row), undefined, 'the tile says it');
 assert.match(row, /aria-label="SoundCloud, not connected"/);
 assert.deepEqual(buttons(row), [MORE_SC, ['addonSignIn', 'Connect SoundCloud']]);
});

test('Spotify signed out shows Connect, and Connect works only for a real click', () => {
 const html = show([spotify({account: {state: 'signedOut', needs: 'premium'}}), soundcloud({state: 'available'})]);
 const row = rowOf(html, SP);
 assert.equal(statusOf(row), undefined);
 assert.match(row, /aria-label="Spotify, not connected"/);
 assert.deepEqual(buttons(row), [MORE_SP, ['addonSignIn', 'Connect Spotify']]);
 assert.equal(addonSignIn(SP, false), false);
 assert.equal(addonSignOut(SP), false);
 assert.equal(openAddonSignIn(SP, true), false);
 assert.deepEqual(sentOps(), []);
 assert.equal(addonSignIn(SP, true), true);
 assert.deepEqual(sentOps(), [['addonAccount', {id: SP, action: 'signIn'}]]);
});

test('Spotify checking its account and starting have no Connect yet', () => {
 let row = rowOf(show([spotify({account: {state: 'checking'}})]), SP);
 assert.equal(statusOf(row), 'Checking your account...');
 assert.deepEqual(buttons(row), [MORE_SP, ['waiting', 'Checking your account...']]);
 row = rowOf(show([spotify({state: 'starting'})]), SP);
 assert.equal(statusOf(row), 'Starting...');
 assert.deepEqual(buttons(row), [MORE_SP, ['waiting', 'Starting...']]);
});

test('Spotify signs in through the browser, with the address, code and Open link on show', () => {
 // Spotify's login failed in Banana's own window, so the host opens the browser instead and the row keeps the link.
 const url = 'https://accounts.spotify.com/pair?code=ABCD&x=%20';
 const row = rowOf(show([spotify({account: {state: 'signingIn', url, code: 'ABCD-1234'}})]), SP);
 assert.equal(statusOf(row), 'Finish in your browser.');
 assert.match(row, /addonurl/);
 assert.match(row, /Your code: <strong class="addoncode">ABCD-1234</);
 assert.doesNotMatch(row, /href=/);
 assert.deepEqual(buttons(row), [['addonOpenSignIn', 'Open link'], ['addonSignOut', 'Cancel']]);
 assert.equal(addonSignIn(SP, true), false);
 assert.equal(openAddonSignIn(SP, true), true);
 assert.equal(addonSignOut(SP), true);
 assert.deepEqual(sentOps(), [['openAddonSignIn', {id: SP}], ['addonAccount', {id: SP, action: 'signOut'}]]);
});

test('a Spotify add-on that Banana did not install says so in every state and signs in through the browser', () => {
 for (const state of ['on', 'starting', 'off', 'changed', 'failed', 'invalid']) {
  const row = rowOf(show([spotify({state, unverified: true})]), SP);
  assert.match(row, /Spotify <span class="addonver">Not from Banana</, state);
  assert.doesNotMatch(rowOf(show([spotify({state})]), SP), /Not from Banana/, state);
 }
 // Banana opens no window for it, so the row must hold the link, or the user would wait for nothing.
 const url = 'https://accounts.spotify.com/pair?code=ABCD';
 const row = rowOf(show([spotify({unverified: true, account: {state: 'signingIn', url, code: 'ABCD-1234'}})]), SP);
 assert.equal(statusOf(row), 'Finish in your browser.');
 assert.match(row, /addonurl/);
 assert.match(row, /Your code: <strong class="addoncode">ABCD-1234</);
 assert.deepEqual(buttons(row), [['addonOpenSignIn', 'Open link'], ['addonSignOut', 'Cancel']]);
 assert.equal(openAddonSignIn(SP, true), true);
 assert.deepEqual(sentOps(), [['openAddonSignIn', {id: SP}]]);
 // The same for one with an id of its own.
 const other = rowOf(show([manual({source: 'spotify', capabilities: ['account'], account: {state: 'signingIn', url, code: 'ABCD-1234'}})]), 'my-addon');
 assert.equal(statusOf(other), 'Finish in your browser.');
 assert.match(other, /Open link/);
});

test('another add-on that signs in through the browser shows the link and code', () => {
 const url = 'https://accounts.example.com/pair?code=ABCD&x=%20';
 const row = rowOf(show([soundcloud({capabilities: ['account'], account: {state: 'signingIn', url, code: 'ABCD-1234'}})]), SC);
 assert.equal(statusOf(row), 'Finish in your browser.');
 assert.match(row, /class="ksm addonurl" title="https:\/\/accounts\.example\.com\/pair\?code=ABCD&amp;x=%20">/);
 assert.match(row, /Your code: <strong class="addoncode">ABCD-1234</);
 assert.deepEqual(buttons(row), [['addonOpenSignIn', 'Open link'], ['addonSignOut', 'Cancel']]);
 assert.doesNotMatch(row, /href=/);
 assert.equal(openAddonSignIn(SC, true), true);
 assert.equal(addonSignOut(SC), true);
 assert.deepEqual(sentOps(), [['openAddonSignIn', {id: SC}], ['addonAccount', {id: SC, action: 'signOut'}]]);
});

test('a sign-in address that is not plain HTTPS is never shown or opened', () => {
 for (const url of [
  'http://spotify.com/pair', 'javascript:alert(1)', 'file:///C:/x.exe', 'https://localhost/x',
  'https://spotify.com@evil.example/', 'https://spotify.com/a b', 'https://spotify.com/<x>',
  'https://spotify.com/' + 'a'.repeat(500)
 ]) {
  const row = rowOf(show([spotify({account: {state: 'signingIn', url, code: 'ABCD'}})]), SP);
  assert.doesNotMatch(row, /addonurl|addoncode|Open link/, url);
  assert.deepEqual(buttons(row), [['addonSignOut', 'Cancel']], url);
  assert.equal(openAddonSignIn(SP, true), false, url);
 }
});

test('signing in with no address and no code points at the app window and has only Cancel', () => {
 const row = rowOf(show([soundcloud({capabilities: ['search', 'account'], account: {state: 'signingIn'}})]), SC);
 assert.equal(statusOf(row), 'Finish in the SoundCloud window.');
 assert.deepEqual(buttons(row), [['addonSignOut', 'Cancel']]);
 assert.doesNotMatch(row, /Open link|addonurl|addoncode/);
 assert.equal(openAddonSignIn(SC, true), false);
 assert.equal(addonSignOut(SC), true);
 assert.deepEqual(sentOps(), [['addonAccount', {id: SC, action: 'signOut'}]]);
});

test('a sign-in that waits in the SoundCloud window offers to show it and to cancel, and the page keeps that field', () => {
 const row = rowOf(show([soundcloud({capabilities: ['search', 'account'], account: {state: 'signingIn', window: true}})]), SC);
 assert.equal(statusOf(row), 'Finish in the SoundCloud window.');
 assert.deepEqual(buttons(row), [['addonOpenSignIn', 'Show window'], ['addonSignOut', 'Cancel']]);
 // The window can be behind others: the button asks the host to bring it forward, naming only the add-on.
 assert.equal(openAddonSignIn(SC, false), false);
 assert.equal(openAddonSignIn(SC, true), true);
 assert.deepEqual(sentOps(), [['openAddonSignIn', {id: SC}]]);
 assert.doesNotMatch(row, /Open link|addonurl|addoncode/);
 const kept = ADDONS.list.find(a => a.id === SC).account;
 assert.equal(kept.window, true);
 // Only a real boolean, and only while signing in.
 for (const bad of ['yes', 1, null]) {
  show([soundcloud({capabilities: ['search', 'account'], account: {state: 'signingIn', window: bad}})]);
  assert.equal(ADDONS.list.find(a => a.id === SC).account.window, false, String(bad));
 }
 show([soundcloud({capabilities: ['search', 'account'], account: {state: 'signedOut', window: true}})]);
 assert.equal(ADDONS.list.find(a => a.id === SC).account.window, false);
 // A host that also sent an address (it must not) still gets no link or code on show.
 const both = rowOf(show([soundcloud({capabilities: ['search', 'account'], account: {state: 'signingIn', window: true, url: 'https://soundcloud.com/signin', code: 'ABCD-1234'}})]), SC);
 assert.doesNotMatch(both, /Open link|addonurl|addoncode/);
});

test('signed in shows who, with Disconnect in the same place; a name with markup stays text', () => {
 const row = rowOf(show([spotify({account: {state: 'signedIn', display: 'Nate <b>'}})]), SP);
 assert.equal(statusOf(row), 'Nate &lt;b&gt;');
 assert.ok(connected(row, 'Spotify'));
 assert.deepEqual(buttons(row), [MORE_SP, ['addonSignOut', 'Disconnect Spotify']]);
 // It asks first: at rest the button holds the question, not the action.
 assert.doesNotMatch(row, /data-act="addonSignOut"/);
 assert.equal(addonSignOut(SP), true);
 assert.deepEqual(sentOps(), [['addonAccount', {id: SP, action: 'signOut'}]]);
 const bare = rowOf(show([spotify({account: {state: 'signedIn'}})]), SP);
 assert.equal(statusOf(bare), undefined);
 assert.ok(connected(bare, 'Spotify'));
});

test('a Disconnect that did not work stays visible on the connected row, with Disconnect to try again', () => {
 const row = rowOf(show([spotify({account: {state: 'signedIn', display: 'Nate', problem: 'signOutFailed'}})]), SP);
 assert.equal(statusOf(row), 'Nate');
 assert.match(row, /Sign-out did not work\. Try again\./);
 assert.deepEqual(buttons(row), [MORE_SP, ['addonSignOut', 'Disconnect Spotify']]);
 const clean = rowOf(show([spotify({account: {state: 'signedIn', display: 'Nate'}})]), SP);
 assert.doesNotMatch(clean, /did not work/);
});

test('an uninstall that could not delete the saved login says so on the row of the add-on that stays', () => {
 const row = rowOf(show([soundcloud({capabilities: ['search', 'account'], problem: 'sessionNotRemoved', account: {state: 'signedIn', display: 'Nate'}})]), SC);
 assert.equal(statusOf(row), 'Nate');
 assert.match(row, /Couldn(?:'|&#39;)t remove your saved login\. Try again\./);
 assert.deepEqual(buttons(row), [MORE_SC, ['addonSignOut', 'Disconnect SoundCloud']]);
 assert.equal(ADDONS.list.find(a => a.id === SC).problem, 'sessionNotRemoved');
 // Uninstall is still in the More menu, to try again.
 assert.ok(menuItems(SC).includes('uninstall'));
});

test('a sign-in that did not work says so and keeps Connect', () => {
 const row = rowOf(show([spotify({account: {state: 'signedOut', problem: 'signInFailed'}})]), SP);
 assert.equal(statusOf(row), 'Sign-in did not work. Try again.');
 assert.deepEqual(buttons(row), [MORE_SP, ['addonSignIn', 'Connect Spotify']]);
 // Spotify turns away an account without Premium, so trying again with the same one would not help.
 const premium = rowOf(show([spotify({account: {state: 'signedOut', needs: 'premium', problem: 'signInFailed'}})]), SP);
 assert.equal(statusOf(premium), 'Sign-in did not work. Check that your account has Premium, then try again.');
});

test('an update shows Update as the main button, and Connect moves to the More menu', () => {
 const html = show([spotify({update: true, account: {state: 'signedOut'}}), soundcloud({update: true})]);
 const row = rowOf(html, SP);
 assert.equal(statusOf(row), undefined);
 assert.deepEqual(buttons(row), [MORE_SP, ['installAddon', 'Update available']]);
 assert.match(row, /class="kdot"/);
 assert.equal(installAddon(SP), true);
 assert.deepEqual(sentOps(), [['installAddon', {id: SP}]]);
 assert.deepEqual(menuItems(SP), ['connect', 'turnOff', 'uninstall']);
 const sc = rowOf(html, SC);
 assert.equal(statusOf(sc), 'Installed');
 assert.deepEqual(buttons(sc), [MORE_SC, ['installAddon', 'Update available']]);
 // Signed in: Disconnect waits in the menu.
 show([spotify({update: true, account: {state: 'signedIn', display: 'Sam'}})]);
 assert.deepEqual(menuItems(SP), ['disconnect', 'turnOff', 'uninstall']);
 // A sign-in in progress comes first; the update and the menu are back after it.
 const signing = rowOf(show([spotify({update: true, account: {state: 'signingIn', url: 'https://accounts.spotify.com/x', code: 'A1'}})]), SP);
 assert.deepEqual(buttons(signing).map(b => b[0]), ['addonOpenSignIn', 'addonSignOut']);
 assert.deepEqual(menuItems(SP), []);
});

test('Disconnect in the ··· menu asks first, and the Spotify library choice stays there during an update', async () => {
 const {setAsking} = await import('../../ui/js/views/settingsKit.js');
 const savedSettings = H.settings;
 H.settings = {...(H.settings || {}), spotifyLibrary: true};
 try {
  show([spotify({update: true, capabilities: ['search', 'account', 'play', 'library'], account: {state: 'signedIn', display: 'Sam'}})]);
  assert.deepEqual(menuItems(SP), ['disconnect', 'spotifyLibrary', 'turnOff', 'uninstall']);
  assert.equal(pickAddonMore(SP, 'disconnect'), true);
  assert.deepEqual(sentOps(), [], 'nothing is sent before the word is pressed');
  const asked = rowOf(sectionHtml('accounts'), SP);
  assert.match(asked, /<span class="kask" role="group" aria-label="Disconnect Spotify"><button type="button" class="go" data-act="addonSignOut" data-addon="spotify-librespot" data-asked="1">Disconnect<\/button>/);
  assert.ok(asked.indexOf('class="kask"') < asked.indexOf('Update available'), 'the question stands before Update');
  setAsking(null);
  assert.doesNotMatch(rowOf(sectionHtml('accounts'), SP), /class="kask"/);
  // A SoundCloud sign-in that failed to restore: Forget saved sign-in asks the same way.
  show([soundcloud({capabilities: ['search', 'play', 'account'], account: {state: 'signedOut', problem: 'sessionRestoreFailed'}})]);
  assert.equal(pickAddonMore(SC, 'disconnect'), true);
  assert.deepEqual(sentOps(), []);
  assert.match(rowOf(sectionHtml('accounts'), SC), /aria-label="Forget saved sign-in for SoundCloud"><button type="button" class="go" data-act="addonSignOut" data-addon="soundcloud-web" data-asked="1">Forget<\/button>/);
 } finally {
  setAsking(null);
  H.settings = savedSettings;
  resetAddons();
 }
});

test('a failed or stopped add-on gets one fixing button and a short reason, before any update', () => {
 let row = rowOf(show([spotify({state: 'failed', problem: 'stopped', update: true})]), SP);
 assert.equal(statusOf(row), 'Stopped unexpectedly.');
 assert.deepEqual(buttons(row), [MORE_SP, ['turnOnAddon', 'Restart']]);
 assert.deepEqual(menuItems(SP), ['update', 'reinstall', 'turnOff', 'uninstall']);
 row = rowOf(show([spotify({state: 'failed', problem: 'didNotStart'})]), SP);
 assert.equal(statusOf(row), 'Didn&#39;t start.');
 assert.equal(toggleAddon(SP, true), true);
 assert.deepEqual(sentOps(), [['setAddonEnabled', {id: SP, enabled: true}]]);
});

test('an add-on that is off or changed gets Turn on', () => {
 let row = rowOf(show([soundcloud({state: 'off'})]), SC);
 assert.equal(statusOf(row), 'Off');
 assert.deepEqual(buttons(row), [MORE_SC, ['turnOnAddon', 'Turn on']]);
 assert.deepEqual(menuItems(SC), ['reinstall', 'uninstall']);
 row = rowOf(show([soundcloud({state: 'changed'})]), SC);
 assert.equal(statusOf(row), 'Changed since you turned it on.');
 assert.deepEqual(buttons(row), [MORE_SC, ['turnOnAddon', 'Turn on']]);
 assert.equal(toggleAddon(SC, true), true);
 assert.deepEqual(sentOps(), [['setAddonEnabled', {id: SC, enabled: true}]]);
});

test('Install that ends with a problem says what happened and can be tried again', () => {
 const texts = {
  notPublished: 'Not available yet.',
  unreachable: 'Couldn&#39;t reach GitHub. Check your connection and try again.',
  rateLimited: 'GitHub is limiting requests. Try again later.',
  refused: 'GitHub or your network refused the request. Try again later.',
  downloadFailed: 'Couldn&#39;t download. Check your connection and try again.',
  badSignature: 'Couldn&#39;t verify the download. Nothing was installed.',
  badPackage: 'The download was incomplete. Nothing was installed.',
  newerSchema: 'Needs a newer version of Banana.',
  tooOld: 'This release is too old to install. Nothing was installed.',
  oldDataNotRemoved: 'Data from the last install is still in use. Try again, or restart your PC first.'
 };
 for (const [problem, text] of Object.entries(texts)) {
  const row = rowOf(show([spotify({state: 'available', problem})]), SP);
  assert.equal(statusOf(row), text, problem);
  assert.deepEqual(buttons(row), [['installAddon', 'Install Spotify']], problem);
  assert.doesNotMatch(row, /disabled/, problem);
 }
});

test('a failed update of an add-on that still works is told on its own line', () => {
 const row = rowOf(show([soundcloud({problem: 'downloadFailed'})]), SC);
 assert.equal(statusOf(row), 'Installed');
 assert.match(row, /class="ksm addonproblem" role="status">Couldn&#39;t download\./);
 // A republished old release is refused with a plain reason on the add-on that keeps working.
 const old = rowOf(show([soundcloud({problem: 'tooOld'})]), SC);
 assert.equal(statusOf(old), 'Installed');
 assert.match(old, /class="ksm addonproblem" role="status">This release is too old to install\. Nothing was installed\./);
});

test('an add-on that cannot be loaded gets Reinstall when it is official', () => {
 const row = rowOf(show([soundcloud({state: 'invalid', problem: 'executable'})]), SC);
 assert.equal(statusOf(row), 'This add-on is missing a valid executable.');
 assert.deepEqual(buttons(row), [MORE_SC, ['installAddon', 'Reinstall']]);
 const mine = rowOf(show([manual({state: 'invalid', problem: 'manifest'})]), 'my-addon');
 assert.deepEqual(buttons(mine).map(b => b[0]), ['addonMore']);
});

test('a hand-copied add-on gets a plain row marked Not from Banana, with a way to turn off and remove', () => {
 const html = show([soundcloud({state: 'available'}), spotify({state: 'available'}), manual()]);
 const row = rowOf(html, 'my-addon');
 assert.match(row, /class="kname"[^>]*>My add-on <span class="addonver">Not from Banana<\/span><\/span>/);
 assert.equal(statusOf(row), 'Installed');
 assert.equal(markOf(row), 'Mine.');
 assert.deepEqual(buttons(row).map(b => b[0]), ['addonMore']);
 assert.doesNotMatch(row, /installAddon|"Install /);
 assert.deepEqual(menuItems('my-addon'), ['turnOff', 'uninstall']);
 assert.doesNotMatch(show([soundcloud({state: 'available'}), spotify({state: 'available'})]), /Not from Banana/);
 const off = rowOf(show([manual({state: 'off'})]), 'my-addon');
 assert.deepEqual(buttons(off), [['addonMore', 'More for My add-on'], ['turnOnAddon', 'Turn on']]);
 // Only an official add-on can be installed or updated from a click.
 show([manual({update: true})]);
 assert.equal(installAddon('my-addon'), false);
 assert.deepEqual(sentOps(), []);
});

test('an official add-on whose files changed, or that is off or stopped, can be repaired with Reinstall in More', () => {
 for (const state of ['changed', 'off', 'failed']) {
  show([soundcloud({state, problem: state === 'failed' ? 'stopped' : undefined})]);
  assert.deepEqual(menuItems(SC).filter(id => id === 'reinstall'), ['reinstall'], state);
  // The menu choice sends the same install the Update button does.
  assert.equal(pickAddonMore(SC, 'reinstall', true), true, state);
  assert.deepEqual(sentOps(), [['installAddon', {id: SC}]], state);
 }
 // A working add-on has nothing to repair, an invalid one already has Reinstall as its main button, and a hand-copied
 // add-on is not Banana's to reinstall.
 show([soundcloud(), spotify({state: 'invalid', problem: 'executable'})]);
 assert.ok(!menuItems(SC).includes('reinstall'));
 assert.ok(!menuItems(SP).includes('reinstall'));
 assert.deepEqual(buttons(rowOf(sectionHtml('accounts'), SP)).map(b => b[1]), ['More for Spotify', 'Reinstall']);
 show([manual({state: 'changed'})]);
 assert.ok(!menuItems('my-addon').includes('reinstall'));
 assert.equal(pickAddonMore('my-addon', 'reinstall', true), false);
});

test('a working official add-on with no signed-install record offers Reinstall in More', () => {
 for (const state of ['on', 'starting']) {
  show([soundcloud({state, unverified: true})]);
  assert.deepEqual(menuItems(SC), ['reinstall', 'turnOff', 'uninstall'], state);
  assert.equal(pickAddonMore(SC, 'reinstall', true), true, state);
  assert.deepEqual(sentOps(), [['installAddon', {id: SC}]], state);
 }
 show([soundcloud({unverified: false})]);
 assert.ok(!menuItems(SC).includes('reinstall'));
});

test('a saved login that could not be removed is said on every installed row state', () => {
 const text = /Couldn(?:'|&#39;)t remove your saved login\. Try again\./g;
 for (const state of ['on', 'starting', 'off', 'changed', 'failed', 'invalid']) {
  const row = rowOf(show([soundcloud({state, problem: 'sessionNotRemoved'})]), SC);
  assert.equal(row.match(text)?.length, 1, state);
 }
});

test('an add-on that could not be removed says so on its row, with Remove to try again', () => {
 const row = rowOf(show([soundcloud({state: 'off', enabled: false, problem: 'notRemoved'})]), SC);
 assert.match(row, /Couldn(?:'|&#39;)t remove it\. Try again\./);
 assert.ok(menuItems(SC).includes('uninstall'));
});

test('Uninstall keeps its confirmation: Keep or Remove, and nothing is sent before Remove', () => {
 show([soundcloud(), spotify({state: 'available'})]);
 assert.equal(pickAddonMore(SC, 'uninstall', true), true);
 sectionHtml('accounts');
 const row = rowOf(sectionHtml('accounts'), SC);
 assert.equal(statusOf(row), 'Remove SoundCloud and its saved data?');
 assert.deepEqual(buttons(row), [['cancelUninstallAddon', 'Keep'], ['confirmUninstallAddon', 'Remove']]);
 assert.deepEqual(sentOps(), []);
 assert.equal(cancelUninstallAddon(), true);
 assert.match(rowOf(sectionHtml('accounts'), SC), /addonMore/);
 assert.equal(confirmUninstallAddon(SC), false);
 assert.deepEqual(sentOps(), []);
 requestUninstallAddon(SC);
 assert.equal(confirmUninstallAddon(SC), true);
 assert.deepEqual(sentOps(), [['uninstallAddon', {id: SC}]]);
 // Nothing to remove while it is not installed, or still installing.
 show([soundcloud({state: 'available'})]);
 assert.equal(requestUninstallAddon(SC), false);
});

test('the More menu offers only what applies', () => {
 show([spotify({account: {state: 'signedOut'}}), soundcloud({state: 'off'})]);
 assert.deepEqual(menuItems(SP), ['turnOff', 'uninstall']);
 assert.deepEqual(menuItems(SC), ['reinstall', 'uninstall']);
 // Menu choices send the same ops as the buttons.
 assert.equal(pickAddonMore(SP, 'turnOff', true), true);
 assert.deepEqual(sentOps(), [['setAddonEnabled', {id: SP, enabled: false}]]);
 assert.equal(pickAddonMore(SP, 'connect', false), false);
 assert.equal(pickAddonMore(SP, 'connect', true), true);
 assert.deepEqual(sentOps(), [['addonAccount', {id: SP, action: 'signIn'}]]);
 assert.equal(pickAddonMore(SP, 'nonsense', true), false);
});

test('Play songs from lists only services that can play now, without rewriting the saved choice', () => {
 const listed = () => {
  const html = sectionHtml('accounts');
  return {
   ids: [...html.matchAll(/data-set="playFrom" data-val="([^"]+)"/g)].map(m => m[1]),
   checked: (/data-val="([^"]+)" aria-checked="true"/.exec(html) || [])[1]
  };
 };
 const saved = () => JSON.parse(globalThis.localStorage.getItem('banana.ui.v1') || '{}').settings?.playFrom;
 show([soundcloud({state: 'available'}), spotify({state: 'available'})]);
 // With only this computer left there is nothing to choose, so the whole card is gone.
 assert.deepEqual(listed(), {ids: [], checked: undefined}, 'nothing installed: no picker');
 assert.doesNotMatch(sectionHtml('accounts'), /Play songs from/);
 show([soundcloud({state: 'installing'}), spotify({state: 'off'})]);
 assert.deepEqual(listed().ids, [], 'installing or off cannot play');
 show([soundcloud(), spotify({account: {state: 'signedOut'}})]);
 assert.deepEqual(listed().ids, ['soundcloud', 'local'], 'SoundCloud has no account to sign in to; Spotify needs one');
 show([soundcloud(), spotify({account: {state: 'signedIn', display: 'a'}})]);
 assert.deepEqual(listed().ids, ['spotify', 'soundcloud', 'local']);
 assert.equal(listed().checked, 'spotify', 'the saved choice');
 show([soundcloud({state: 'failed', problem: 'stopped'}), spotify({account: {state: 'checking'}})]);
 assert.deepEqual(listed().ids, [], 'a stopped add-on or one still checking its account cannot play');
 show([soundcloud(), spotify({state: 'available'})]);
 assert.match(sectionHtml('accounts'), /Play songs from/, 'two choices: the card is back');
 assert.equal(saved(), undefined, 'nothing was saved by listing');
});

test('a hand-copied provider that is on counts for Play songs from, like an official one', () => {
 const ids = () => [...sectionHtml('accounts').matchAll(/data-set="playFrom" data-val="([^"]+)"/g)].map(m => m[1]);
 show([soundcloud({state: 'available'}), spotify({state: 'available'}), manual({source: 'soundcloud'})]);
 assert.deepEqual(ids(), ['soundcloud', 'local'], 'a copied SoundCloud provider that is on can play');
 show([soundcloud({state: 'available'}), spotify({state: 'available'}), manual({source: 'spotify', capabilities: ['search', 'account'], account: {state: 'signedOut'}})]);
 assert.deepEqual(ids(), [], 'a copied provider with an account still needs the sign-in');
 show([soundcloud({state: 'available'}), spotify({state: 'available'}), manual({source: 'spotify', capabilities: ['search', 'account'], account: {state: 'signedIn', display: 'a'}})]);
 assert.deepEqual(ids(), ['spotify', 'local']);
 show([soundcloud({state: 'available'}), spotify({state: 'available'}), manual({source: 'soundcloud', state: 'off'})]);
 assert.deepEqual(ids(), [], 'off cannot play');
});

test('a menu opened over a modal dialog sits inside it, and goes home when no dialog is open', async () => {
 const {seatMenu} = await import('../../ui/js/ui/menu.js');
 const node = name => ({name, parentNode: null, appendChild(child) { child.parentNode = this; }});
 const body = node('body'), dialog = node('dialog'), menu = node('menu');
 menu.parentNode = body;
 const real = document.querySelector;
 try {
  document.querySelector = sel => sel === 'dialog[open]' ? dialog : null;
  seatMenu(menu);
  assert.equal(menu.parentNode, dialog, 'in the top layer, so it shows and takes clicks');
  document.querySelector = () => null;
  seatMenu(menu);
  assert.equal(menu.parentNode, body, 'back where the page wrote it');
 } finally { document.querySelector = real; }
});

test('without the add-on ops the rows keep their old Connect', () => {
 resetAddons();
 const saved = window.banana.installAddon;
 window.banana.installAddon = undefined;
 try {
  const html = sectionHtml('accounts');
  assert.match(html, /data-act="accountConnect" data-service="spotify" aria-label="Connect Spotify"/);
  assert.match(html, /data-act="accountConnect" data-service="soundcloud" aria-label="Connect SoundCloud"/);
  assert.doesNotMatch(html, /installAddon|addonMore/);
 } finally {
  if (saved === undefined) delete window.banana.installAddon; else window.banana.installAddon = saved;
 }
});

test('the manual update check shows only when the host offers it', () => {
 const addons = [soundcloud(), spotify({state: 'available'})];
 assert.doesNotMatch(show(addons), /Check for add-on updates|checkAddonUpdates/);
 assert.equal(checkAddonUpdates(), false);
 assert.doesNotMatch(show(addons, {can_check_updates: false}), /Check for add-on updates/);
 assert.equal(checkAddonUpdates(), false);
 assert.deepEqual(sentOps(), []);

 const html = show(addons, {can_check_updates: true});
 assert.match(html, /data-act="checkAddonUpdates" aria-label="Check for add-on updates" data-tip>/);
 assert.equal(checkAddonUpdates(), true);
 assert.deepEqual(sentOps(), [['checkAddonUpdates', undefined]]);
 assert.match(show(addons, {can_check_updates: true, checking_updates: true}), /data-act="checkAddonUpdates" aria-label="Checking" data-tip aria-disabled="true"><svg class="spin"/);
 // The flag goes away with the next list that does not carry it.
 assert.doesNotMatch(show(addons), /Check for add-on updates/);
});

test('after a check for all add-ons its button says what came of it, once, and no row repeats it', () => {
 const list = extra => ({addons: [soundcloud(extra), spotify({state: 'available'})], can_check_updates: true});
 show(list().addons, {can_check_updates: true, checking_updates: true});
 onAddons(list({notice: 'upToDate'}));
 let html = sectionHtml('accounts');
 assert.match(html, /data-act="checkAddonUpdates" aria-label="Up to date"/);
 assert.match(html, /class="sr" role="status">Up to date</);
 assert.doesNotMatch(html, /Already up to date/);
 onAddons({...list(), checking_updates: true});
 onAddons(list({update: true}));
 html = sectionHtml('accounts');
 assert.match(html, /data-act="checkAddonUpdates" aria-label="Update available"/);
 // A check that failed says so on the row, never "Up to date".
 resetAddons();
 onAddons({...list(), checking_updates: true});
 onAddons(list({problem: 'unreachable'}));
 assert.match(sectionHtml('accounts'), /Couldn&#39;t reach GitHub/);
});

test('a calm up-to-date notice shows after a check and clears on the next action or when Settings changes', () => {
 const html = show([soundcloud({notice: 'upToDate'}), spotify({state: 'available'})]);
 assert.equal(addonNoticeText(ADDONS.list[0]), 'Already up to date.');
 assert.match(rowOf(html, SC), /class="ksm addonnotice" role="status">Already up to date\.</);
 assert.equal(installAddon(SC), true);
 assert.equal(addonNoticeText(ADDONS.list[0]), '');
 assert.doesNotMatch(sectionHtml('accounts'), /addonnotice/);

 onAddons({addons: [soundcloud({notice: 'upToDate'})]});
 setSettingsTab('accounts');
 setSettingsTab('playback');
 assert.equal(addonNoticeText(ADDONS.list[0]), '');
 onAddons({addons: [soundcloud({notice: 'upToDate'})]});
 closeSettings();
 assert.equal(addonNoticeText(ADDONS.list[0]), '');
});

test('the add-on list is cleaned: unknown fields, states and update values are dropped', () => {
 show([soundcloud({update: 'yes'}), {id: 'x', state: 'unknown'}, {id: SP, state: 'off', source: 'spotify', official: true, update: true}]);
 assert.equal(ADDONS.list.length, 2);
 assert.equal(ADDONS.list[0].update, false);
 assert.equal(ADDONS.list[1].update, true);
});

test('Accounts asks the host for fresh settings on open and tab switch, and an add-on list waits for an equalizer drag', () => {
 resetAddons();
 const savedSettings = H.settings;
 const dlg = globalThis.document.querySelector('#settings');
 const wasOpen = dlg.open;
 const prevHtml = dlg.innerHTML;
 const prevQs = dlg.querySelector;
 env.take();
 try {
  H.settings = {mode: 'local', keepInTray: true, mediaKeys: true, folders: []};
  dlg.open = false;
  openSettingsAt('accounts');
  assert.deepEqual(sentOps().filter(([op]) => op === 'requestSettings').length, 1);
  closeSettings();
  setSettingsTab('playback');
  assert.equal(sentOps().filter(([op]) => op === 'requestSettings').length, 0);
  setSettingsTab('accounts');
  assert.equal(sentOps().filter(([op]) => op === 'requestSettings').length, 1);

  H.settings = {
   mode: 'local',
   sound: {available: true, eqOn: true, preset: 'flat', steps: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0], normalization: 'off', crossfade: false, crossfadeSec: 4}
  };
  dlg.open = true;
  dlg.innerHTML = '<div class="sentinel">held</div>';
  dlg.querySelector = () => ({scrollTop: 0});
  bandInput({dataset: {band: '0'}, disabled: false, value: '3', setAttribute() {}});
  assert.equal(eqDragging(), true);
  onAddons({addons: [soundcloud()]});
  assert.equal(dlg.innerHTML, '<div class="sentinel">held</div>');
  bandEnd();
  assert.equal(eqDragging(), false);
  assert.notEqual(dlg.innerHTML, '<div class="sentinel">held</div>');
 } finally {
  dlg.querySelector = prevQs;
  dlg.open = wasOpen;
  dlg.innerHTML = prevHtml;
  H.settings = savedSettings;
  resetAddons();
 }
});

// What the More menu holds for an add-on, read from the menu the page opens.
function menuItems(id) {
 const menu = globalThis.document.querySelector('#menu');
 const opener = {
  getAttribute: () => null, setAttribute() {}, focus() {},
  getBoundingClientRect: () => ({left: 0, right: 0, top: 0, bottom: 0})
 };
 menu._items = null;
 if (!openAddonMore(opener, id)) return [];
 return menu._items.map(item => item.id);
}

test('a row says Loading until the host sends its list, and Removing while an add-on goes', () => {
 resetAddons();
 for (const id of [SC, SP]) {
  const row = rowOf(sectionHtml('accounts'), id);
  assert.equal(statusOf(row), 'Loading...');
 }
 onAddons({addons: [soundcloud(), spotify({state: 'available'})]});
 assert.equal(statusOf(rowOf(sectionHtml('accounts'), SP)), 'Not installed');
 assert.equal(requestUninstallAddon(SC), true);
 assert.equal(confirmUninstallAddon(SC), true);
 const going = rowOf(sectionHtml('accounts'), SC);
 assert.equal(statusOf(going), 'Removing...');
 assert.deepEqual(buttons(going), [['waiting', 'Removing...']]);
 assert.deepEqual(menuItems(SC), []);
 // One that could not be removed is back with its reason.
 onAddons({addons: [soundcloud({state: 'off', problem: 'notRemoved'})]});
 const kept = rowOf(sectionHtml('accounts'), SC);
 assert.equal(statusOf(kept), 'Off');
 assert.match(kept, /Couldn&#39;t remove it\. Try again\./);
 resetAddons();
});

test('Removing stays until a list shows how the uninstall ended', () => {
 const status = () => statusOf(rowOf(sectionHtml('accounts'), SC));
 const remove = (over) => {
  resetAddons();
  onAddons({addons: [soundcloud(over)]});
  assert.equal(requestUninstallAddon(SC), true);
  assert.equal(confirmUninstallAddon(SC), true);
 };
 // With SoundCloud's sign-in window open the host answers at once with the add-on still there, and removes it later.
 remove();
 onAddons({addons: [soundcloud()]});
 onAddons({addons: [soundcloud({state: 'off', enabled: false})]});
 assert.equal(status(), 'Removing...');
 onAddons({addons: [soundcloud({state: 'available'})]});
 assert.equal(status(), 'Not installed');
 // A failed update's line was there before, so it says nothing about this uninstall.
 remove({problem: 'downloadFailed'});
 onAddons({addons: [soundcloud({problem: 'downloadFailed'})]});
 assert.equal(status(), 'Removing...');
 // Every way it can fail ends it, also the same failure a second time, and so does an update that got in first.
 for (const [before, after] of [[{}, {problem: 'sessionNotRemoved'}], [{problem: 'notRemoved'}, {state: 'off', problem: 'notRemoved'}], [{}, {state: 'installing'}]]) {
  remove(before);
  onAddons({addons: [soundcloud(after)]});
  assert.notEqual(status(), 'Removing...', JSON.stringify(after));
 }
 resetAddons();
});

test('focus follows the row: installing holds it on the row, then it returns to the next control', () => {
 resetAddons();
 const prevQs = globalThis.document.querySelector;
 const focused = [];
 try {
  onAddons({addons: [soundcloud({update: true}), spotify({state: 'available'})]});
  assert.match(sectionHtml('accounts'), /data-addon-row="soundcloud-web" tabindex="-1"/);
  globalThis.document.querySelector = sel => {
   if (sel.includes('data-addon-row="soundcloud-web"')) return {focus: () => focused.push('row')};
   if (sel.includes('data-act="addonMore"') && sel.includes('soundcloud-web')) return {disabled: false, focus: () => focused.push('more')};
   if (sel.includes('data-act="cancelUninstallAddon"') && sel.includes('soundcloud-web')) return {disabled: false, focus: () => focused.push('keep')};
   // A button that is not on the page is not found.
   if (sel.includes('data-act=') || sel.includes('data-ask=')) return null;
   return prevQs.call(globalThis.document, sel);
  };
  assert.equal(installAddon(SC), true);
  onAddons({addons: [soundcloud({state: 'installing'})]});
  onAddons({addons: [soundcloud()]});
  // Armed from the menu, Keep takes focus; cancelling returns it to More.
  assert.equal(requestUninstallAddon(SC), true);
  assert.equal(cancelUninstallAddon(), true);
  assert.deepEqual(focused, ['row', 'more', 'keep', 'more']);
 } finally {
  globalThis.document.querySelector = prevQs;
  resetAddons();
 }
});

test('the check button and a waiting row keep the keyboard where it was', () => {
 resetAddons();
 const prevQs = globalThis.document.querySelector;
 const dlg = globalThis.document.querySelector('#settings');
 const wasOpen = dlg.open, prevHtml = dlg.innerHTML, prevDlgQs = dlg.querySelector;
 const prevActive = Object.getOwnPropertyDescriptor(globalThis.document, 'activeElement');
 const setActive = el => Object.defineProperty(globalThis.document, 'activeElement', {value: el, configurable: true});
 const focused = [];
 let shown = [];
 const body = {};
 const focusable = dataset => ({dataset, closest: sel => (sel === '#settings .sbody' ? body : null)});
 try {
  openSettingsAt('accounts');
  dlg.open = true;
  dlg.querySelector = () => ({scrollTop: 0});
  globalThis.document.querySelector = sel => {
   if (sel === '#setPanel') return {focus: () => focused.push('panel')};
   if (sel === '#settings .sbody [data-act="checkAddonUpdates"]') return {disabled: /checkAddonUpdates"[^>]* disabled/.test(dlg.innerHTML), focus: () => focused.push('check')};
   if (sel === '#settings .sbody [data-addon-row="soundcloud-web"]') return {focus: () => focused.push('row')};
   const act = /data-act="(\w+)"\]\[data-addon="soundcloud-web"/.exec(sel)?.[1];
   if (act) return shown.includes(act) ? {disabled: false, focus: () => focused.push(act)} : null;
   return prevQs.call(globalThis.document, sel);
  };
  onAddons({addons: [soundcloud()], can_check_updates: true});
  // A check: the pressed button waits, keeps the focus and does not start a second check.
  setActive(focusable({act: 'checkAddonUpdates'}));
  focused.length = 0;
  env.take();
  onAddons({addons: [soundcloud()], can_check_updates: true, checking_updates: true});
  assert.equal(checkAddonUpdates(), false);
  assert.deepEqual(sentOps(), []);
  onAddons({addons: [soundcloud({notice: 'upToDate'})], can_check_updates: true});
  assert.deepEqual(focused, ['check', 'check']);

  // Settings drawn again for another reason leaves the focus on the row.
  setActive(focusable({addonRow: SC}));
  focused.length = 0;
  onBridge({op: 'settings', payload: {mode: 'local', keepInTray: true, mediaKeys: true, folders: []}});
  assert.ok(!focused.includes('panel'), focused.join());

  // Turn on: the row holds the focus while the add-on starts, then Connect gets it, not More.
  onAddons({addons: [soundcloud({state: 'off', capabilities: ['search', 'account', 'play']})]});
  setActive(focusable({act: 'turnOnAddon', addon: SC}));
  shown = ['addonMore'];
  focused.length = 0;
  onAddons({addons: [soundcloud({state: 'starting', capabilities: ['search', 'account', 'play']})]});
  assert.equal(focused.at(-1), 'row');
  setActive(focusable({addonRow: SC}));
  shown = ['addonSignIn', 'addonMore'];
  onAddons({addons: [soundcloud({capabilities: ['search', 'account', 'play'], account: {state: 'signedOut'}})]});
  assert.equal(focused.at(-1), 'addonSignIn');
 } finally {
  if (prevActive) Object.defineProperty(globalThis.document, 'activeElement', prevActive);
  else delete globalThis.document.activeElement;
  globalThis.document.querySelector = prevQs;
  dlg.querySelector = prevDlgQs;
  dlg.open = wasOpen;
  dlg.innerHTML = prevHtml;
  resetAddons();
 }
});

test('a list refresh does not pull focus back when the user moved elsewhere, and a removed add-on hands focus to the panel', () => {
 resetAddons();
 const prevQs = globalThis.document.querySelector;
 const prevActive = Object.getOwnPropertyDescriptor(globalThis.document, 'activeElement');
 const setActive = el => Object.defineProperty(globalThis.document, 'activeElement', {value: el, configurable: true});
 const focused = [];
 try {
  const other = {dataset: {act: 'closeSettings'}, closest: () => null};
  const scRow = {dataset: {addonRow: SC}, closest: () => null};
  globalThis.document.querySelector = sel => {
   if (sel.includes('data-addon-row="soundcloud-web"')) return {focus: () => focused.push('row')};
   if (sel.includes('data-act="addonMore"') && sel.includes('soundcloud-web')) return {disabled: false, focus: () => focused.push('more')};
   if (sel.includes('data-act=') || sel.includes('data-ask=')) return null;
   if (sel === '#setPanel') return {focus: () => focused.push('panel')};
   return prevQs.call(globalThis.document, sel);
  };
  onAddons({addons: [soundcloud({update: true})]});
  setActive(scRow);
  assert.equal(installAddon(SC), true);
  onAddons({addons: [soundcloud({state: 'installing'})]});
  assert.deepEqual(focused, ['row']);

  focused.length = 0;
  setActive(other);
  onAddons({addons: [soundcloud({notice: 'upToDate'})]});
  assert.deepEqual(focused, []);

  // Armed uninstall, user tabbed elsewhere: no pull back to More.
  assert.equal(requestUninstallAddon(SC), true);
  focused.length = 0;
  onAddons({addons: [soundcloud()]});
  assert.deepEqual(focused, []);

  // Confirmed uninstall: focus goes to the row, never to a button that could install again.
  setActive(scRow);
  assert.equal(requestUninstallAddon(SC), true);
  focused.length = 0;
  assert.equal(confirmUninstallAddon(SC), true);
  assert.deepEqual(focused, ['row']);
  focused.length = 0;
  setActive(scRow);
  onAddons({addons: [soundcloud({state: 'available'})]});
  assert.deepEqual(focused, ['row']);

  // A hand-copied add-on that disappears hands focus to the panel.
  onAddons({addons: [manual({state: 'off'})]});
  setActive({dataset: {addonRow: 'my-addon'}, closest: () => null});
  assert.equal(requestUninstallAddon('my-addon'), true);
  assert.equal(confirmUninstallAddon('my-addon'), true);
  focused.length = 0;
  setActive(globalThis.document.body);
  onAddons({addons: []});
  assert.deepEqual(focused, ['panel']);
 } finally {
  if (prevActive) Object.defineProperty(globalThis.document, 'activeElement', prevActive);
  else delete globalThis.document.activeElement;
  globalThis.document.querySelector = prevQs;
  resetAddons();
 }
});
