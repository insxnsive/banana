import {appleOn} from './apple.js';
import {MENU_ICONS, accountButton} from './logic/accountRows.js';
import {pacer} from './logic/pace.js';
import {hasOp, send} from './host.js';
import {setSpotifyInstalled, soloistPart, soloistSaved, spotifyAddonChanged} from './soloist.js';
import {bannerIndex} from './artistLook.js';
import {sources} from './logic/searchSources.js';
import {route} from './router.js';
import {artPath, identKey, scLink} from './logic/clean.js';
import {cleanCredits, spotifyId} from './logic/spotify.js';
import {leaveScLibrary, onScLibraryArt, resetScLibrary, syncScLibrary} from './scLibrary.js';
import {onSpotifyLikesArt, resetSpotifyLikes, setSpotifyLibrary, spotifyLibraryAddon, spotifyLibraryChosen, syncSpotifyLikes} from './spotifyLikes.js';
import {onSpotifyCover, onSpotifyCoverArt, wantSpotifyCovers} from './spotifyCovers.js';
import {noteSpotifyPlaylistCover, onSpotifyPlaylistsArt, resetSpotifyPlaylists, syncSpotifyPlaylists} from './spotifyPlaylists.js';
import {RUN, onSpotifyPlaylistPage} from './spotifyRun.js';
import {RECENT_SONGS} from './logic/recentSongs.js';
import {cleanDate} from './logic/trackDates.js';
import {runBus} from './scRunBus.js';
import {H, Lib, forgetRecentSongs, store} from './state.js';
import {scSetLink, scUserLink} from './soundcloud.js';
import {onScHomeArt, resetScHome, scHomeChoice, scHomeMoved, setScHome, syncScHome} from './views/scHome.js';
import {artArrived, artHtml, fadeCover, songCover} from './ui/art.js';
import {$, $$, esc} from './ui/dom.js';
import {closeMenu, openMenu} from './ui/menu.js';
import {renderView, watchCover} from './views/index.js';
import {eqDragging, holdRefresh, refreshSettings} from './views/settings.js';
import {askHtml, btnHtml, flashDone, ic, isAskingFor, isDone, logo, moreHtml, row, setAsking, tileHtml} from './views/settingsKit.js';

const STATES = new Set(['available', 'installing', 'off', 'starting', 'on', 'failed', 'changed', 'invalid']);
const OFFICIAL_SOURCES = new Set(['apple', 'local']);
const PROBLEMS = new Set([
 'manifest', 'executable', 'tooMany', 'newerSchema', 'tooOld', 'didNotStart', 'stopped', 'sourceTaken',
 'notPublished', 'unreachable', 'rateLimited', 'refused', 'downloadFailed', 'badSignature', 'badPackage', 'sessionNotRemoved', 'notRemoved', 'oldDataNotRemoved'
]);
const NOTICES = new Set(['upToDate']);
const CAPABILITIES = new Set(['search', 'resolve', 'browse', 'browseTracks', 'play', 'account', 'catalogSearch', 'library', 'related', 'home']);
/* The most artists and albums or playlists one `providerSearchCatalog` may hold, as the host allows. */
const MAX_SEARCH_ARTISTS = 10;
const MAX_SEARCH_COLLECTIONS = 10;
/* Why an artist or album page could not be loaded, as the host says it. */
const PAGE_PROBLEMS = new Set(['offline', 'rateLimited', 'notFound', 'signedOut', 'timedOut', 'off']);
const COLLECTION_KINDS = new Set(['album', 'ep', 'single', 'playlist']);
const MAX_ADDONS = 32;
const MAX_RESULTS = 50;
// An artist's page can also hold this many releases of others (`appearsOn`).
const MAX_APPEARS_ON = 20;
const MAX_QUERY_BYTES = 120;
const MAX_REF_BYTES = 500;
/* Songs follow the typing at the pace of logic/pace.js. */
/* Artists and albums are asked for only once the text has not changed for this long, whenever its songs were asked for. A word
   typed quickly then costs no lookups, and the songs are not slowed by them. */
const CATALOG_IDLE_MS = 400;
const SEARCH_TIMEOUT_MS = 15000;
/* The host sends one request for artists and albums at a time. This one may first wait out the 15 s of the one before it and
   then has 15 s of its own, so the page gives up only after both, with some room for the host's own clock. */
const CATALOG_TIMEOUT_MS = 2 * SEARCH_TIMEOUT_MS + 2000;
/* Answers kept for going back to a query (deleting a letter, picking a recent search): how many, and for how long. */
const SEARCH_CACHE_SIZE = 16;
const SEARCH_CACHE_MS = 5 * 60 * 1000;
const SAFE_HTTPS = /^https:\/\/[^\s<>"]{1,192}$/;
const ACCOUNT_STATES = new Set(['checking', 'signedOut', 'signingIn', 'signedIn']);
const ACCOUNT_ACTS = ['addonOpenSignIn', 'addonSignIn', 'addonSignOut', 'turnOnAddon', 'installAddon', 'addonMore'];
// The same rule as the host's: HTTPS, a plain host name and URL characters only, at most 500 long.
const SIGN_IN_URL = /^https:\/\/[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+([/?#][A-Za-z0-9\-._~:/?#=&%+]*)?$/;
const USER_CODE = /^[A-Za-z0-9 -]{1,32}$/;

const PROBLEM_TEXT = {
 manifest: 'This add-on has an invalid manifest file.',
 executable: 'This add-on is missing a valid executable.',
 tooMany: 'Banana already loaded the maximum number of add-ons.',
 newerSchema: 'This add-on needs a newer version of Banana.',
 tooOld: 'This add-on release is too old to install. Nothing was installed.',
 didNotStart: 'This add-on did not start.',
 stopped: 'This add-on stopped unexpectedly.',
 sourceTaken: 'Another add-on already serves this source.',
 notPublished: 'Not published yet.',
 unreachable: 'Couldn\'t reach GitHub. Check your connection and try again.',
 rateLimited: 'GitHub is limiting requests. Try again later.',
 refused: 'GitHub or your network refused the request. Try again later.',
 downloadFailed: 'Download failed. Check your connection and try again.',
 badSignature: 'Download could not be verified. Nothing was installed.',
 badPackage: 'The download was incomplete or invalid. Nothing was installed.',
 sessionNotRemoved: 'Banana could not remove the saved sign-in, so the add-on was kept. Try again.',
 notRemoved: 'Banana could not remove this add-on, because something is still using its folder. It is turned off. Try again.',
 oldDataNotRemoved: 'Data from the last install is still in use, so nothing was installed. Try again, or restart your PC first.'
};

const NOTICE_TEXT = {
 upToDate: 'Already up to date.'
};

const ACCOUNT_PROBLEM_TEXT = {
 signInFailed: 'Sign-in did not work. Try again.',
 signOutFailed: 'Sign-out did not work. Try again.',
 reconnect: 'Last.fm needs you to connect again.',
 sessionRestoreFailed: 'The saved SoundCloud sign-in could not be restored.'
};
// A service that needs Premium does not say why it turned an account away, so the row names the likely reason.
const accountProblemText = account => account.problem === 'signInFailed' && account.needsPremium
 ? 'Sign-in did not work. Check that your account has Premium, then try again.'
 : ACCOUNT_PROBLEM_TEXT[account.problem];

// `canCheck` is true while the host offers a manual update check, `checking` while one runs.
export const ADDONS = {list: [], canCheck: false, checking: false};
const providerSearches = new Map();
const providerArtists = new Map();
const providerCollections = new Map();
let pendingUninstall = null;
// The add-on the host was asked to remove, until its next list.
let removing = null;
// Whether the host has sent its list yet. Before that nothing is known about an add-on.
let listed = false;
let installingFocusId = null;
let postUninstallFocusId = null;
const addonNotices = new Map();

function cleanText(value, max) {
 return typeof value === 'string' ? Array.from(value.trim()).slice(0, max).join('') : '';
}

function cleanHomepage(value) {
 if (typeof value !== 'string') return '';
 const url = value.trim();
 return url.length <= 200 && SAFE_HTTPS.test(url) ? url : '';
}

function cleanAccount(raw) {
 if (!raw || typeof raw !== 'object' || !ACCOUNT_STATES.has(raw.state)) return null;
 const signingIn = raw.state === 'signingIn';
 const url = signingIn && typeof raw.url === 'string' && raw.url.length <= 500 && SIGN_IN_URL.test(raw.url) ? raw.url : '';
 const code = url && typeof raw.code === 'string' && USER_CODE.test(raw.code) ? raw.code : '';
 return {
  state: raw.state,
  display: cleanText(raw.display, 80),
  needsPremium: raw.needs === 'premium',
  url,
  code,
  // True while the sign-in waits in a window of Banana's own, which has no address or code to show.
  window: signingIn && raw.window === true,
  problem: Object.hasOwn(ACCOUNT_PROBLEM_TEXT, raw.problem) ? raw.problem : null
 };
}

function cleanAddon(raw) {
 if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
 const id = cleanText(raw.id, 64);
 const state = STATES.has(raw.state) ? raw.state : null;
 if (!id || !state) return null;
 const name = cleanText(raw.name, 80) || id;
 const version = cleanText(raw.version, 32);
 const kind = cleanText(raw.kind, 24);
 const source = cleanText(raw.source, 32);
 const capabilities = Array.isArray(raw.capabilities)
  ? raw.capabilities.filter(c => typeof c === 'string' && CAPABILITIES.has(c))
  : [];
 const description = cleanText(raw.description, 300);
 const disclaimer = cleanText(raw.disclaimer, 600);
 const homepage = cleanHomepage(raw.homepage);
 const problem = PROBLEMS.has(raw.problem) ? raw.problem : null;
 const notice = NOTICES.has(raw.notice) ? raw.notice : null;
 const official = typeof raw.official === 'boolean' ? raw.official : null;
 const enabled = typeof raw.enabled === 'boolean' ? raw.enabled : null;
 const update = raw.update === true;
 const unverified = raw.unverified === true;
 const account = state === 'on' ? cleanAccount(raw.account) : null;
 return {id, name, version, kind, source, capabilities, description, disclaimer, homepage, state, problem, notice, official, enabled, update, unverified, account};
}

export function resetAddons() {
 ADDONS.list = [];
 refusedSources.clear();
 listed = false;
 removing = null;
 SPOTIFY_BROWSE.refusedIn = null;
 SPOTIFY_BROWSE.following = false;
 SPOTIFY_BROWSE.home = [];
 ADDONS.canCheck = false;
 ADDONS.checking = false;
 pendingUninstall = null;
 installingFocusId = null;
 lastfmPending = null;
 lastfmOpened = '';
 postUninstallFocusId = null;
 addonNotices.clear();
 resetProviderSearch();
 searchCache.clear();
 resetProviderBrowse();
 resetScLibrary();
 resetSpotifyLikes();
 resetScHome();
 resetSpotifyPlaylists();
}

export function clearUninstallConfirm() {
 pendingUninstall = null;
 postUninstallFocusId = null;
}

export function clearAddonNotices() {
 installingFocusId = null;
 postUninstallFocusId = null;
 addonNotices.clear();
}

export function addonNoticeText(addon) {
 if (!addon) return '';
 const code = addonNotices.get(addon.id);
 return (code && NOTICE_TEXT[code]) || '';
}

export function pendingUninstallId() {
 return pendingUninstall;
}

function refreshSettingsSafe() {
 const dlg = $('#settings');
 if (dlg && dlg.open) {
  if (eqDragging()) holdRefresh();
  else refreshSettings();
 }
}

function escAddonAttr(id) {
 return typeof CSS !== 'undefined' && typeof CSS.escape === 'function' ? CSS.escape(id) : id.replace(/["\\]/g, '\\$&');
}

const DISCONNECT_ASK = id => 'addonSignOut|' + JSON.stringify({addon: id});
/* The add-on whose Disconnect question `el` opens, or null. */
const askedAddon = el => ADDONS.list.find(a => el?.dataset?.ask === DISCONNECT_ASK(a.id))?.id || null;

function focusAddonAction(act, id) {
 if (typeof id !== 'string' || !id) return false;
 // Disconnect asks first, so at rest its button only carries the question.
 const el = $('#settings .sbody [data-act="' + act + '"][data-addon="' + escAddonAttr(id) + '"]') || (act === 'addonSignOut' ? $('#settings .sbody [data-ask="' + escAddonAttr(DISCONNECT_ASK(id)) + '"]') : null);
 if (el && !el.disabled && typeof el.focus === 'function') { el.focus({preventScroll: true}); return true; }
 return false;
}

function focusAddonRow(id) {
 if (typeof id !== 'string' || !id) return false;
 const el = $('#settings .sbody [data-addon-row="' + escAddonAttr(id) + '"]');
 if (el && typeof el.focus === 'function') { el.focus({preventScroll: true}); return true; }
 return false;
}

function isFocusOnAddon(el, id) {
 if (!el || !id) return false;
 if (el.dataset?.addon === id || el.dataset?.addonRow === id) return true;
 const row = typeof el.closest === 'function' ? el.closest('[data-addon-row]') : null;
 return row?.dataset?.addonRow === id;
}

function focusMovedElsewhere(active, id) {
 if (!active) return false;
 if (typeof document !== 'undefined' && (active === document.body || active === document.documentElement)) return false;
 return !isFocusOnAddon(active, id);
}

/* On its way to the state that shows the next button: the row has none to press yet. */
const settling = addon => addon.state === 'installing' || addon.state === 'starting' || (addon.state === 'on' && addon.account?.state === 'checking');

function restoreAddonFocus(id) {
 return focusAddonAction('addonSignIn', id)
  || focusAddonAction('addonSignOut', id)
  || focusAddonAction('turnOnAddon', id)
  || focusAddonAction('installAddon', id)
  || focusAddonAction('addonMore', id)
  || focusAddonRow(id);
}

export function onAddons(payload) {
 if (!payload || typeof payload !== 'object' || !Array.isArray(payload.addons)) return;
 const clearedId = pendingUninstall;
 const uninstalledId = postUninstallFocusId;
 const active = typeof document !== 'undefined' ? document.activeElement : null;
 const inBody = !!active && typeof active.closest === 'function' && !!active.closest('#settings .sbody');
 const asked = inBody ? askedAddon(active) : null;
 const activeAddon = inBody ? (active.dataset?.addon || active.dataset?.addonRow || asked) : null;
 const activeAccountAct = asked ? 'addonSignOut' : activeAddon && ACCOUNT_ACTS.includes(active.dataset?.act) ? active.dataset.act : null;
 const spotifyWas = browseStatus('spotify'), streamingWas = streamingReady(), noneWas = !addonsPending() && !addonSetUp(), likesWas = !!spotifyLibraryAddon();
 const playedWas = [...new Set(ADDONS.list.map(a => a.source))].filter(servicePlayable);
 const spotifyStoppedWas = stopped('spotify'), listedWas = listed;
 ADDONS.list = payload.addons.slice(0, MAX_ADDONS).map(cleanAddon).filter(Boolean);
 refusedSources.clear();
 // Songs an add-on played go from Jump back in once nothing can play them: after a sign-out, Turn off or Uninstall. An
 // update, a restart or an account check only pauses the add-on, so they stay.
 // Every stopped source, not only the first: `some` would stop at the first that had songs.
 let recentGone = playedWas.filter(stopped).map(forgetRecentOf).some(Boolean);
 // Spotify songs saved by an earlier run (logic/recentSongs.js) also go when Spotify is found stopped at the start, or stops
 // before anything played in this run: Spotify refused the sign-in, or the add-on is off or gone.
 if (RECENT_SONGS.on && stopped('spotify') && (!listedWas || !spotifyStoppedWas) && forgetRecentOf('spotify')) recentGone = true;
 // The end of a Spotify sign-in (a sign-out, Turn off or Uninstall, also one that follows an account check) starts a new
 // round for Home's Spotify shelves (views/spotifyHome.js).
 if (!spotifyStoppedWas && stopped('spotify')) SPOTIFY_BROWSE.signin++;
 ADDONS.canCheck = payload.can_check_updates === true;
 const checked = ADDONS.checking;
 ADDONS.checking = payload.checking_updates === true;
 listed = true;
 removing = null;
 pendingUninstall = null;
 postUninstallFocusId = null;
 addonNotices.clear();
 for (const addon of ADDONS.list) {
  // After Check for add-on updates its button says so for all of them.
  if (addon.notice && !checked) addonNotices.set(addon.id, addon.notice);
 }
 if (checked && !ADDONS.checking && !ADDONS.list.some(a => a.problem)) flashDone('addonCheck', refreshSettingsSafe);
 for (const src of [...providerSearches.keys()]) {
  if (!canProviderSearch(src)) {
   clearProviderEntry(providerSearches.get(src));
   providerSearches.delete(src);
   evictProviderSearchSongs(src);
  }
 }
 for (const key of [...searchCache.keys()]) if (!canProviderSearch(key.split('\u0000')[0])) searchCache.delete(key);
 for (const [key, entry] of [...providerArtists.entries()]) {
  if (!canProviderBrowse(entry.source)) {
   clearProviderEntry(entry);
   providerArtists.delete(key);
  }
 }
 for (const [key, entry] of [...providerCollections.entries()]) {
  if (!canProviderBrowse(entry.source)) {
   clearProviderEntry(entry);
   providerCollections.delete(key);
  }
 }
 syncScLibrary();
 syncSpotifyLikes();
 const scHomeChanged = syncScHome();
 syncSpotifyPlaylists();
 // Spotify's pages belong to the account: another sign-in state starts them over.
 const spotifyChanged = browseStatus('spotify') !== spotifyWas;
 if (spotifyChanged) dropPages('spotify');
 const trackedInstallId = installingFocusId
  || (activeAddon && ADDONS.list.some(a => a.id === activeAddon && a.state === 'installing') ? activeAddon : null);
 // Soloist is only offered beside the Spotify add-on. An update shows it as installing, which changes nothing.
 const spotifyAddons = ADDONS.list.filter(a => a.source === 'spotify');
 const soloistChanged = !spotifyAddons.some(a => a.state === 'installing')
  && setSpotifyInstalled(spotifyAddons.some(a => a.state !== 'available'));
 lastfmAdvance(true);
 refreshSettingsSafe();
 if (trackedInstallId) {
  if (focusMovedElsewhere(active, trackedInstallId)) {
   installingFocusId = null;
  } else {
   const tracked = ADDONS.list.find(a => a.id === trackedInstallId);
   if (tracked && settling(tracked)) {
    installingFocusId = tracked.id;
    focusAddonRow(tracked.id);
   } else {
    installingFocusId = null;
    if (tracked) restoreAddonFocus(tracked.id);
   }
  }
 } else if (uninstalledId) {
  if (!focusMovedElsewhere(active, uninstalledId)) {
   const stillThere = ADDONS.list.find(a => a.id === uninstalledId);
   if (stillThere) {
    focusAddonRow(stillThere.id);
   } else {
    const panel = $('#setPanel');
    if (panel && typeof panel.focus === 'function') panel.focus({preventScroll: true});
   }
  }
 } else if (clearedId && !focusMovedElsewhere(active, clearedId)) {
  focusAddonAction('addonMore', clearedId) || focusAddonRow(clearedId);
 } else if (activeAddon && !eqDragging()) {
  const addon = ADDONS.list.find(a => a.id === activeAddon);
  if (activeAccountAct && activeAccountAct !== 'addonMore' && addon && settling(addon)) {
   // The button that was pressed waits. Focus waits with it on the row, then goes to the button that comes next.
   installingFocusId = activeAddon;
   focusAddonRow(activeAddon);
  // A step replaces the row's buttons, so focus moves to the one that took their place.
  } else if (!activeAccountAct || (!focusAddonAction(activeAccountAct, activeAddon) && !ACCOUNT_ACTS.some(act => focusAddonAction(act, activeAddon)))) {
   focusAddonRow(activeAddon);
  }
 }
 if (soloistChanged) spotifyAddonChanged();
 // Home and Liked songs point to Search while an add-on can play and nothing else is there. Home offers the services while
 // none is set up.
 const emptyChanged = ((streamingWas !== streamingReady() || noneWas !== !addonSetUp() || recentGone) && route.name === 'home') || ((streamingWas !== streamingReady() || likesWas !== !!spotifyLibraryAddon()) && route.name === 'liked');
 if (route.name === 'search' || emptyChanged || ((scHomeChanged || spotifyChanged) && route.name === 'home') || (spotifyChanged && PAGE_ROUTES.spotify.includes(route.name))) renderView({keepFocus: true});
}

export const hasAddons = () => ADDONS.list.length > 0;

export function searchAddonFor(source) {
 if (typeof source !== 'string' || !source || OFFICIAL_SOURCES.has(source)) return null;
 return ADDONS.list.find(a => a.state === 'on' && a.source === source && a.capabilities.includes('search')) || null;
}

/* Sources whose add-on just answered a search with `signedOut` while its account still shows signed in. The host then asks the
   add-on and sends `addons` in any case, which settles it. */
const refusedSources = new Set();

/* Whether the add-on of `source` would only answer that nobody is signed in, so it is not asked. SoundCloud is searched
   signed out: its account is for the listener's library. */
export function searchSignedOut(source) {
 const account = source !== 'soundcloud' && searchAddonFor(source)?.account?.state;
 return account === 'signedOut' || account === 'signingIn' || (!!account && refusedSources.has(source));
}

export const canProviderSearch = source => hasOp('providerSearch') && !!searchAddonFor(source) && !searchSignedOut(source);

export const signedOutSearchSources = () => [...new Set(ADDONS.list.map(a => a.source))].filter(searchSignedOut);

/* The add-on of `source` that has stopped and can be restarted, as in Settings > Accounts. */
export function stoppedSearchAddon(source) {
 if (!hasOp('setAddonEnabled') || searchAddonFor(source)) return null;
 return ADDONS.list.find(a => a.state === 'failed' && a.source === source && !OFFICIAL_SOURCES.has(a.source)) || null;
}

/* What a search in `source` waits for: `signedOut`, `missing` (its add-on is not installed), `off`, `starting`, or '' when none
   of these is it. */
export function searchAddonNeed(source) {
 if (searchSignedOut(source)) return 'signedOut';
 if (!canInstallAddons() || !listed || canProviderSearch(source)) return '';
 const own = ADDONS.list.filter(a => a.source === source && a.state !== 'available' && a.state !== 'installing');
 return !own.length ? 'missing' : ['off', 'starting'].find(state => own.some(a => a.state === state)) || '';
}

/* Whether `source` can also be asked for artists, albums and playlists. */
export const canCatalogSearch = source => hasOp('providerSearchCatalog') && canProviderSearch(source)
 && searchAddonFor(source).capabilities.includes('catalogSearch');

export function browseAddonFor(source) {
 if (typeof source !== 'string' || !source || OFFICIAL_SOURCES.has(source)) return null;
 return ADDONS.list.find(a => a.state === 'on' && a.source === source && a.capabilities.includes('browse')) || null;
}

export const canProviderBrowse = source => hasOp('providerArtist') && hasOp('providerCollection') && !!browseAddonFor(source);

/* What stands between the user and the artist pages of a source whose account they need: `missing` (no add-on), `off`, `old`
   (it has no pages), `checking`, `signedOut`, or `ready`. */
export function browseStatus(source) {
 if (!hasOp('providerArtist') || !hasOp('providerCollection')) return 'missing';
 const addon = browseAddonFor(source);
 if (!addon) {
  const own = ADDONS.list.filter(a => a.source === source && a.state !== 'available' && a.state !== 'installing');
  if (own.some(a => a.state === 'starting')) return 'checking';
  return own.some(a => a.state === 'on') ? 'old' : own.length ? 'off' : 'missing';
 }
 if (!addon.capabilities.includes('account')) return 'ready';
 const state = addon.account?.state;
 return state === 'signedIn' ? 'ready' : !state || state === 'checking' ? 'checking' : 'signedOut';
}

/* Whether the running add-on of `source` lists all of an artist's tracks a page at a time. One that does not (an older
   release) keeps the artist page to the tracks its artist answer held. */
export const canBrowseTracks = source => hasOp('providerArtistTracks') && !!browseAddonFor(source)?.capabilities.includes('browseTracks');

/* Whether the songs of `source` can get related songs: `missing` (no add-on), `off`, `starting`, `old` (the running one
   cannot name them) or `ready`. Empty when this Banana has no add-ons or has not listed them yet. */
export function relatedStatus(source) {
 if (!hasOp('providerRelated') || !ADDONS.list.length) return '';
 const own = ADDONS.list.filter(a => a.source === source);
 const running = own.find(a => a.state === 'on');
 if (running) return running.capabilities.includes('related') ? 'ready' : 'old';
 if (own.some(a => a.state === 'starting')) return 'starting';
 return own.some(a => a.state !== 'available' && a.state !== 'installing') ? 'off' : 'missing';
}
/* Asks for songs related to the track at `ref`. The answer goes to radio.js. */
export const requestProviderRelated = (source, ref) => (relatedStatus(source) === 'ready' ? send('providerRelated', {source, ref}) : null);

export function activeSearchProviderSources() {
 if (!hasOp('providerSearch')) return [];
 const out = [];
 for (const a of ADDONS.list) {
  if (a.state === 'on' && a.source && !OFFICIAL_SOURCES.has(a.source) && a.capabilities.includes('search') && !out.includes(a.source) && !searchSignedOut(a.source)) {
   out.push(a.source);
  }
 }
 return out;
}

/* Whether `source` was left for good: no add-on of it is installed, or each one is off or signed out. */
function stopped(source) {
 const own = ADDONS.list.filter(a => a.source === source && a.state !== 'available');
 return own.every(a => a.state === 'off' || (a.state === 'on' && a.account?.state === 'signedOut'));
}
/* Takes the songs of `source` out of recently played. They were never saved (state.js), unless recently played from every
   source is switched on: then the saved list loses them too. True when there were any. */
const forgetRecentOf = source => forgetRecentSongs(s => s?.identity?.addon?.source === source);

/* Whether the listener set up an add-on: one is installed, also when it is off, stopped or signed out. */
export const addonSetUp = () => ADDONS.list.some(a => a.state !== 'available' && a.state !== 'installing');
export const canInstallAddons = () => hasOp('installAddon');
/* The host has not named its add-ons yet, so nobody can say whether one is set up. */
export const addonsPending = () => canInstallAddons() && !listed;

/* Whether an add-on can find and play songs now (Spotify, SoundCloud), so a page with nothing on it can point to Search. */
export const streamingReady = () => activeSearchProviderSources().some(servicePlayable);

export function toggleAddon(id, enabled) {
 if (!hasOp('setAddonEnabled') || typeof id !== 'string' || !id) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 if (!addon || addon.state === 'available' || addon.state === 'installing') return false;
 if (addon.state === 'invalid' && enabled !== false) return false;
 installingFocusId = null;
 postUninstallFocusId = null;
 addonNotices.clear();
 send('setAddonEnabled', {id: addon.id, enabled: enabled === true});
 return true;
}

// Signing in and opening the link happen only for a click the user made, never for a script-made event.
export function addonSignIn(id, trusted) {
 if (trusted !== true || !hasOp('addonAccount')) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 if (addon?.account?.state !== 'signedOut') return false;
 send('addonAccount', {id: addon.id, action: 'signIn'});
 return true;
}

function canForgetSession(addon) {
 return addon?.id === OFFICIAL_ID.soundcloud && addon.account?.state === 'signedOut'
  && ['sessionRestoreFailed', 'signOutFailed'].includes(addon.account.problem);
}

const canSignOut = addon => hasOp('addonAccount') && (['signingIn', 'signedIn'].includes(addon?.account?.state) || canForgetSession(addon));
/* Disconnect and Forget saved sign-in from a ··· menu ask first, like the round button: the row shows the question. */
const askingSignOut = id => isAskingFor('addonSignOut', {addon: id});
function askSignOut(id) {
 const addon = ADDONS.list.find(a => a.id === id);
 if (!canSignOut(addon)) return false;
 setAsking('addonSignOut', {addon: id});
 refreshSettingsSafe();
 const word = $('#settings .kask .go');
 if (word && typeof word.focus === 'function') word.focus({preventScroll: true});
 return true;
}
/* The round button whose question is open: drawn as its word with an x. */
const signOutAskBtn = (addon, label) => {
 const word = canForgetSession(addon) ? 'Forget' : 'Disconnect';
 return {...rowBtn('addonSignOut', word, addon.id), name: (word === 'Forget' ? 'Forget saved sign-in for ' : 'Disconnect ') + label, ask: word};
};

// Also cancels a sign-in that is waiting for the user.
export function addonSignOut(id) {
 const addon = ADDONS.list.find(a => a.id === id);
 const state = addon?.account?.state;
 if (!canSignOut(addon)) return false;
 send('addonAccount', {id: addon.id, action: 'signOut'});
 if (addon.source === 'soundcloud' && state === 'signedIn') leaveScLibrary();
 return true;
}

export function openAddonSignIn(id, trusted) {
 if (trusted !== true || !hasOp('openAddonSignIn')) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 if (!addon?.account?.url && addon?.account?.window !== true) return false;
 send('openAddonSignIn', {id: addon.id});
 return true;
}

export function installAddon(id) {
 if (!hasOp('installAddon') || typeof id !== 'string' || !id) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 if (!addon || addon.official !== true || addon.state === 'installing') return false;
 installingFocusId = addon.id;
 postUninstallFocusId = null;
 addonNotices.clear();
 send('installAddon', {id: addon.id});
 return true;
}

export function requestUninstallAddon(id) {
 if (!hasOp('uninstallAddon') || typeof id !== 'string' || !id) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 if (!addon || addon.state === 'available' || addon.state === 'installing') return false;
 installingFocusId = null;
 postUninstallFocusId = null;
 addonNotices.clear();
 pendingUninstall = addon.id;
 refreshSettingsSafe();
 focusAddonAction('cancelUninstallAddon', addon.id);
 return true;
}

export function cancelUninstallAddon() {
 if (pendingUninstall === null) return false;
 const id = pendingUninstall;
 pendingUninstall = null;
 refreshSettingsSafe();
 focusAddonAction('addonMore', id) || focusAddonRow(id);
 return true;
}

export function confirmUninstallAddon(id) {
 if (!hasOp('uninstallAddon') || typeof id !== 'string' || !id || pendingUninstall !== id) return false;
 const addon = ADDONS.list.find(a => a.id === id);
 pendingUninstall = null;
 if (!addon || addon.state === 'available' || addon.state === 'installing') {
  refreshSettingsSafe();
  focusAddonRow(id);
  return false;
 }
 postUninstallFocusId = addon.id;
 removing = addon.id;
 send('uninstallAddon', {id: addon.id});
 refreshSettingsSafe();
 focusAddonRow(addon.id);
 return true;
}

export function sourceInfo(sourceId) {
 const known = sources.find(s => s.id === sourceId);
 if (known) {
  const mark = '<svg class="addonsrc-ic" viewBox="0 0 24 24" width="13" height="13" fill="currentColor" aria-hidden="true"><path d="' + known.logo + '"/></svg>';
  return {label: known.name, html: '<span class="addonsrc">' + mark + '<span>' + esc(known.name) + '</span></span>'};
 }
 if (!sourceId) return {label: '', html: ''};
 return {label: sourceId, html: '<span class="addonsrc"><span>' + esc(sourceId) + '</span></span>'};
}

/* ---------- Accounts rows ----------
   Spotify and SoundCloud each get one row in Settings > Accounts that follows their add-on: one short status line, and one
   main button in the same place for whatever comes next (Install, Connect, Update, Turn on...). Everything else sits in a
   small More menu. A hand-copied add-on gets a plain row of its own, marked "Not from Banana". One copied in under an
   official id keeps the service's row, because it takes that add-on's place, with the same mark. */
const ROW_SOURCES = ['spotify', 'soundcloud'];
const SERVICE_LABEL = {spotify: 'Spotify', soundcloud: 'SoundCloud', lastfm: 'Last.fm'};
const OFFICIAL_ID = {spotify: 'spotify-librespot', soundcloud: 'soundcloud-web', 'last.fm': 'lastfm'};
const RISK_FALLBACK = {
 spotify: 'Unofficial. Needs Premium. Use at your own risk.',
 soundcloud: 'Unofficial. Use at your own risk.'
};
// What else connecting does, behind the same mark.
const RISK_MORE = {spotify: ' Connecting also shows your Spotify library in Banana.'};
const ROW_PROBLEM = {
 notPublished: 'Not available yet.',
 unreachable: 'Couldn\'t reach GitHub. Check your connection and try again.',
 rateLimited: 'GitHub is limiting requests. Try again later.',
 refused: 'GitHub or your network refused the request. Try again later.',
 downloadFailed: 'Couldn\'t download. Check your connection and try again.',
 badSignature: 'Couldn\'t verify the download. Nothing was installed.',
 badPackage: 'The download was incomplete. Nothing was installed.',
 newerSchema: 'Needs a newer version of Banana.',
 tooOld: 'This release is too old to install. Nothing was installed.',
 sessionNotRemoved: 'Couldn\'t remove your saved login. Try again.',
 notRemoved: 'Couldn\'t remove it. Try again.',
 oldDataNotRemoved: 'Data from the last install is still in use. Try again, or restart your PC first.'
};
const FAILED_TEXT = {
 didNotStart: 'Didn\'t start.',
 stopped: 'Stopped unexpectedly.',
 sourceTaken: 'Another add-on already serves this service.',
 tooMany: 'Banana already loaded the most add-ons it can.'
};
const rowProblem = code => (code && (ROW_PROBLEM[code] || PROBLEM_TEXT[code])) || '';
/* A row is made as data (rowModel) and drawn in rowHtml: its buttons as {act, label, icon, id, disabled, busy}, its lines as {kind, text}. */
const rowBtn = (act, label, id, opts = {}) => ({...accountButton(act, label), id, disabled: !!opts.disabled, busy: !!opts.busy});
const rowBtnHtml = b => b.act === null ? btnHtml(null, b.label, 'refresh-cw', {state: 'working'})
 : b.ask ? askHtml(b.act, b.name, b.ask, b.icon, {addon: b.id}, {disabled: b.disabled})
 : btnHtml(b.act, b.name || b.label, b.icon, {data: {addon: b.id}, disabled: b.disabled, dot: b.dot});
// Something is under way and there is nothing to press: a turning arrow in the place of the next button.
const waitBtn = (label, id) => ({act: null, label, id});
const LINE_HTML = {
 url: t => '<span class="ksm addonurl" title="' + esc(t) + '">' + esc(t) + '</span>',
 code: t => '<span class="ksm">Your code: <strong class="addoncode">' + esc(t) + '</strong></span>',
 problem: t => '<span class="ksm addonproblem" role="status">' + esc(t) + '</span>',
 note: t => '<span class="ksm">' + esc(t) + '</span>'
};

export function serviceAddon(source) {
 return ADDONS.list.find(a => a.official === true && a.source === source) || null;
}

// Whether songs of `source` can play right now: an add-on that serves it is on, and signed in where it has an account.
// Any provider counts, official or copied in by hand, because the host starts both and only one serves a source at a
// time. A host without add-ons does not decide this here, so the page keeps listing every service it always did.
export function servicePlayable(source) {
 if (!hasOp('installAddon')) return true;
 return ADDONS.list.some(addon => addon.source === source && addon.state === 'on'
  && (!addon.capabilities.includes('account') || addon.account?.state === 'signedIn'));
}

// What the More menu holds for an add-on, as the page sees it now.
function moreItems(addon, extra = []) {
 const items = [...extra];
 // Reinstall puts back the signed release's files. It is the repair for an official add-on whose files changed or that
 // is off or stopped; an invalid one has it as its main button already. A working one gets it while Banana has no record
 // that it came from a signed release (`unverified`), since that is how it gets one.
 const repairable = addon.state === 'changed' || addon.state === 'off' || addon.state === 'failed' || addon.unverified === true;
 if (repairable && addon.official === true && hasOp('installAddon')) items.push({id: 'reinstall', label: 'Reinstall'});
 const switchOn = addon.state === 'on' || addon.state === 'starting' || addon.state === 'failed' || (addon.state === 'invalid' && addon.enabled === true);
 if (switchOn && hasOp('setAddonEnabled')) items.push({id: 'turnOff', label: 'Turn off'});
 if (addon.state !== 'available' && addon.state !== 'installing' && hasOp('uninstallAddon')) items.push({id: 'uninstall', label: 'Uninstall'});
 return items;
}

// Whether the add-on's files are not a signed release that Banana installed: another id, or an official one on files
// from somewhere else (`unverified`).
const notFromBanana = addon => !!addon && (addon.official === false || addon.unverified === true);

function signingInPart(addon, label) {
 const account = addon.account;
 const lines = [];
 let status;
 // Banana opens a sign-in window of its own for an add-on whose account says so (`window`), and for one that gives
 // neither an address nor a code. The row then says only that, with Cancel and no address, code or Open link. Every
 // other add-on, Spotify included, signs in through the browser, so the address, code and Open link are shown. For
 // the Spotify add-on that Banana installed, the host also opens the browser by itself.
 const inWindow = account.window === true || (!account.url && !account.code);
 if (inWindow) {
  status = 'Finish in the ' + label + ' window.';
 } else {
  status = 'Finish in your browser.';
  if (account.url) lines.push({kind: 'url', text: account.url});
  if (account.code) lines.push({kind: 'code', text: account.code});
 }
 const main = [];
 // Banana's own SoundCloud window can end up behind other windows: the same message brings it forward.
 if (account.window === true && hasOp('openAddonSignIn')) main.push(rowBtn('addonOpenSignIn', 'Show window', addon.id));
 else if (!inWindow && account.url && hasOp('openAddonSignIn')) main.push(rowBtn('addonOpenSignIn', 'Open link', addon.id));
 main.push(rowBtn('addonSignOut', 'Cancel', addon.id, {disabled: !hasOp('addonAccount')}));
 return {status, lines, main};
}

function rowModel(addon, label) {
 const id = addon ? addon.id : OFFICIAL_ID[label.toLowerCase()];
 const state = addon ? addon.state : 'available';
 const canInstall = hasOp('installAddon') && !!addon && addon.official === true;
 const update = !!addon && addon.update === true && addon.official === true && canInstall;
 const model = {status: '', lines: [], main: [], menu: [], connected: addon?.account?.state === 'signedIn'};
 if (!addon || state === 'available') {
  model.status = rowProblem(addon?.problem) || (addon || listed ? 'Not installed' : 'Loading...');
  model.main = [{...rowBtn('installAddon', 'Install', id, {disabled: !canInstall}), name: 'Install ' + label}];
  return model;
 }
 if (state === 'installing') {
  model.status = 'Installing...';
  model.main = [waitBtn('Downloading and checking the add-on.', id)];
  return model;
 }
 if (pendingUninstall === addon.id) {
  model.status = addon.source === 'spotify' && soloistSaved()
   ? 'Remove ' + label + ', its saved data and your Soloist setup?' : 'Remove ' + label + ' and its saved data?';
  model.main = [rowBtn('cancelUninstallAddon', 'Keep', id), rowBtn('confirmUninstallAddon', 'Remove', id)];
  return model;
 }
 if (removing === addon.id) {
  model.status = 'Removing...';
  model.main = [waitBtn('Removing...', id)];
  return model;
 }
 const updateItem = update ? [{id: 'update', label: 'Update'}] : [];
 const mainUpdate = {...rowBtn('installAddon', 'Update available', id), dot: true};
 const canToggle = hasOp('setAddonEnabled');
 // A failed update or uninstall of an installed add-on is told on a line of its own; its row carries on as before. A
 // failed or invalid row says its problem as the status instead.
 const ownLine = state === 'on' || state === 'starting' || state === 'off' || state === 'changed';
 const installProblem = ownLine && addon.problem ? rowProblem(addon.problem) : '';
 if (installProblem) model.lines.push({kind: 'problem', text: installProblem});
 if (state === 'invalid') {
  model.status = rowProblem(addon.problem) || 'This add-on can\'t be loaded.';
  if (addon.official === true && canInstall) model.main = [rowBtn('installAddon', 'Reinstall', id)];
  model.menu = moreItems(addon);
  return model;
 }
 if (state === 'failed') {
  model.status = FAILED_TEXT[addon.problem] || rowProblem(addon.problem) || 'Stopped unexpectedly.';
  model.main = [rowBtn('turnOnAddon', 'Restart', id, {disabled: !canToggle})];
  model.menu = moreItems(addon, updateItem);
  return model;
 }
 if (state === 'off' || state === 'changed') {
  model.status = (state === 'changed' ? 'Changed since you turned it on.' : 'Off')
   + (update ? ' \u00b7 Update available' : '');
  model.main = [rowBtn('turnOnAddon', 'Turn on', id, {disabled: !canToggle})];
  model.menu = moreItems(addon, updateItem);
  return model;
 }
 if (state === 'starting') {
  model.status = 'Starting...';
  model.main = [waitBtn('Starting...', id)];
  model.menu = moreItems(addon, updateItem);
  return model;
 }
 // On.
 const account = addon.account;
 if (account?.state === 'signingIn') {
  const part = signingInPart(addon, label);
  model.status = part.status;
  model.lines.unshift(...part.lines);
  // Cancel is the way out; the ··· menu is back after it.
  model.main = part.main;
  return model;
 }
 let accountMain = [];
 let accountItem = null, libraryItem = null;
 const canAct = hasOp('addonAccount');
 if (!account) {
  model.status = addon.capabilities.includes('account') ? 'Checking your account...' : 'Installed';
  if (addon.capabilities.includes('account')) accountMain = [waitBtn('Checking your account...', id)];
 } else if (account.state === 'checking') {
  model.status = 'Checking your account...';
  accountMain = [waitBtn('Checking your account...', id)];
 } else if (account.state === 'signedIn') {
  // The check on the tile says that it is connected.
  model.status = account.display;
  // A Disconnect that did not work leaves the account connected; the row says so and keeps Disconnect to try again.
  if (account.problem) model.lines.push({kind: 'note', text: accountProblemText(account)});
  accountMain = canAct ? [{...rowBtn('addonSignOut', 'Disconnect', id), name: 'Disconnect ' + label, ask: 'Disconnect'}] : [];
  accountItem = canAct ? {id: 'disconnect', label: 'Disconnect'} : null;
  if (showsLibraryChoice(addon)) libraryItem = {id: 'spotifyLibrary', icon: spotifyLibraryChosen() ? 'eye-off' : 'eye', label: spotifyLibraryChosen() ? 'Hide my Spotify library' : 'Show my Spotify library'};
 } else {
  model.status = account.problem ? accountProblemText(account) : '';
  accountMain = [{...rowBtn('addonSignIn', 'Connect', id, {disabled: !canAct}), name: 'Connect ' + label}];
  accountItem = canAct ? {id: 'connect', label: 'Connect'} : null;
 }
 // SoundCloud on Home can be turned on and off signed in or out.
 if (showsHomeChoice(addon)) libraryItem = {id: 'soundcloudHome', icon: scHomeChoice() ? 'eye-off' : 'eye', label: scHomeChoice() ? 'Hide SoundCloud from Home' : 'Show SoundCloud on Home'};
 const forgetItem = canAct && canForgetSession(addon) ? [{id: 'disconnect', label: 'Forget saved sign-in'}] : [];
 if (update) {
  model.main = [mainUpdate];
  const actions = accountItem ? [accountItem] : [];
  if (libraryItem) actions.push(libraryItem);
  model.menu = moreItems(addon, [...actions, ...forgetItem]);
 } else {
  model.main = accountMain;
  model.menu = moreItems(addon, [...(libraryItem ? [libraryItem] : []), ...forgetItem]);
 }
 // Disconnect or Forget picked in the ··· menu: its question stands before the row's other buttons until answered.
 if (askingSignOut(id) && canSignOut(addon) && !model.main.some(b => b.ask)) model.main = [signOutAskBtn(addon, label), ...model.main];
 return model;
}
/* The SoundCloud add-on that has shelves for Home, where this Banana keeps the choice. */
const showsHomeChoice = addon => addon.source === 'soundcloud' && addon.capabilities.includes('home') && hasOp('setSetting') && typeof H.settings?.soundcloudHome === 'boolean';
/* The Spotify add-on that can read the account's library, where this Banana keeps the choice. */
const showsLibraryChoice = addon => addon.source === 'spotify' && addon.capabilities.includes('library') && hasOp('setSetting') && typeof H.settings?.spotifyLibrary === 'boolean';

// `manual` is a row of its own, for an add-on that is not one of the services.
function rowHtml(addon, label, manual = false) {
 const model = rowModel(addon, label);
 const id = addon ? addon.id : OFFICIAL_ID[label.toLowerCase()];
 // An official service shows Banana's own short line, not the longer text an installed release carries in its manifest. A
 // hand-copied add-on has only its own.
 const risk = manual ? (addon && addon.disclaimer) || '' : RISK_FALLBACK[label.toLowerCase()] || '';
 const noticeText = addon ? addonNoticeText(addon) : '';
 const source = manual ? '' : label.toLowerCase();
 // Soloist only helps Spotify, so it is a button in this row, and what it has to say is on this row's second line.
 const solo = source === 'spotify' ? soloistPart(!addon || addon.state === 'available') : null;
 const own = !solo?.asks;
 const lines = [
  model.status ? '<span class="ksm addonstate" role="status">' + esc(model.status) + '</span>' : '',
  ...model.lines.map(l => LINE_HTML[l.kind](l.text)),
  noticeText ? '<span class="ksm addonnotice" role="status">' + esc(noticeText) + '</span>' : '',
  solo ? solo.line : ''
 ].filter(Boolean).join('');
 const more = model.menu.length ? moreHtml('addonMore', 'More for ' + label, {addon: id}) : '';
 return row({
  k: 'addon-' + id, tile: true, attrs: ' data-addon-row="' + esc(id) + '" tabindex="-1"',
  leadHtml: tileHtml(label, manual ? ic('puzzle') : logo(source === 'apple' ? 'appleMusic' : source), {on: model.connected}),
  nameHtml: esc(label) + (notFromBanana(addon) ? ' <span class="addonver">Not from Banana</span>' : ''),
  marks: [risk && {kind: 'risk', text: risk + (manual ? '' : RISK_MORE[source] || '')}],
  lineHtml: lines,
  control: own ? (solo && pendingUninstall !== id ? solo.button : '') + more + model.main.map(rowBtnHtml).join('') : solo.button
 });
}

// The button keeps the keyboard's place while a check runs, and says for a moment what came of it.
function checkRowHtml() {
 const done = !ADDONS.checking && isDone('addonCheck');
 const name = ADDONS.checking ? 'Checking' : done ? (ADDONS.list.some(a => a.update) ? 'Update available' : 'Up to date') : 'Check for add-on updates';
 return row({k: 'addonUpdates', cls: 'tiled', lead: 'puzzle', name: 'Add-on updates',
  control: '<span class="sr" role="status">' + (done ? name : '') + '</span>' + btnHtml('checkAddonUpdates', name, 'refresh-cw', {state: ADDONS.checking ? 'working' : done ? 'done' : '', keep: true})});
}

// The add-on rows of Music services, in order: Spotify, SoundCloud, any hand-copied add-on, then the update check.
export function addonRowsHtml() {
 const rows = ROW_SOURCES.map(source => rowHtml(serviceAddon(source), SERVICE_LABEL[source]));
 for (const addon of ADDONS.list) {
  if (addon.official === false) rows.push(rowHtml(addon, addon.name, true));
 }
 if (ADDONS.canCheck && hasOp('checkAddonUpdates')) rows.push(checkRowHtml());
 return rows.join('');
}

/* ---------- Last.fm, on Integrations ----------
   One row like Discord's: a tile, the name, one line and a switch. Turning it on connects: it installs or turns on the
   add-on first when it has to, asks for a sign-in and opens Last.fm's page. Turning it off stops sending by turning the
   add-on off; the sign-in stays for next time. Disconnect and the add-on's other steps sit in the small menu. Only a
   click of the listener's starts this, and what it started ends after two minutes. */
const LASTFM_PENDING_MS = 120000;
/* How long the row says Last.fm is opening after the sign-in was asked for, while no answer came. Above the app's own wait
   for the add-on (15 s), which itself waits up to 10 s for Last.fm. */
const LASTFM_ASK_MS = 30000;
let lastfmPending = null;
// The sign-in page the row opened by itself, so that its link says "again" only then.
let lastfmOpened = '';
/* The row opens a page without a click on it only for Banana's own signed add-on, and only Last.fm's own sign-in page
   (docs/addons.md, Sign-in). Anything else waits for the listener to press Open link. */
function lastfmOpensItself(addon, url) {
 if (addon.official !== true || addon.unverified === true) return false;
 try {
  const page = new URL(url);
  return page.protocol === 'https:' && page.host === 'www.last.fm' && page.pathname === '/api/auth' && !page.username && !page.password;
 } catch { return false; }
}
// While it is on, the song playing now shows on Last.fm too.
export const lastfmSends = () => 'Sends your ' + (appleOn() ? 'Apple Music and Spotify' : 'Spotify') + ' songs, and the one playing now.';

// What the row shows now: the switch (on, disabled, busy), its one line, whether it offers the page again, and the menu.
export function lastfmView() {
 const addon = serviceAddon('lastfm');
 const id = addon ? addon.id : OFFICIAL_ID['last.fm'];
 const state = addon ? addon.state : 'available';
 const now = Date.now();
 if (lastfmPending && now - lastfmPending.at > LASTFM_PENDING_MS) lastfmPending = null;
 const view = {id, on: !!lastfmPending, disabled: false, busy: false, sub: lastfmSends(), account: '', quiet: false, link: false, confirm: false, menu: [], tag: notFromBanana(addon)};
 const update = !!addon && addon.update === true && addon.official === true && hasOp('installAddon');
 // Turn off is the switch's; the update check's own answers belong to Settings > Accounts, not beside a sign-in.
 const menu = (extra = []) => moreItems(addon, [...(update ? [{id: 'update', label: 'Update'}] : []), ...extra]).filter(item => item.id !== 'turnOff');
 if (!addon || state === 'available') {
  view.disabled = !(hasOp('installAddon') && addon?.official === true);
  if (!view.on && addon?.problem) view.sub = rowProblem(addon.problem);
  return view;
 }
 if (state === 'installing') return {...view, on: true, busy: true, sub: 'Downloading and checking the add-on.'};
 if (pendingUninstall === addon.id) return {...view, confirm: true, sub: 'Remove Last.fm and its saved data?'};
 view.menu = menu();
 if (state === 'invalid') return {...view, on: false, disabled: true, sub: rowProblem(addon.problem) || 'This add-on can\'t be loaded.'};
 if (state === 'failed') return {...view, sub: FAILED_TEXT[addon.problem] || 'Stopped unexpectedly.', disabled: !hasOp('setAddonEnabled')};
 if (state === 'off' || state === 'changed') {
  if (state === 'changed' && !view.on) view.sub = 'Changed since you turned it on.';
  return {...view, disabled: !hasOp('setAddonEnabled')};
 }
 if (state === 'starting') return {...view, on: true, busy: true, sub: 'Starting...'};
 const account = addon.account;
 if (!account || account.state === 'checking') return {...view, on: true, busy: true, sub: 'Checking your account...'};
 if (account.state === 'signingIn') {
  const link = !!account.url && hasOp('openAddonSignIn') && (lastfmOpened === account.url ? 'again' : 'open');
  return {...view, on: true, sub: 'Waiting for you on Last.fm.', link};
 }
 if (account.state === 'signedIn') {
  view.menu = menu(hasOp('addonAccount') ? [{id: 'disconnect', label: 'Disconnect'}] : []);
  const name = account.display ? 'Connected as ' + account.display : 'Connected';
  // Disconnect from the menu asks first: its word and x stand before the switch.
  const ask = askingSignOut(addon.id) && hasOp('addonAccount') ? askHtml('addonSignOut', 'Disconnect Last.fm', 'Disconnect', accountButton('addonSignOut', 'Disconnect').icon, {addon: addon.id}) : '';
  return {...view, on: true, connected: true, ask, account: account.display || '', sub: account.problem ? accountProblemText(account) : name};
 }
 // Signed out: while the sign-in just asked for has no answer yet, it is opening (a failed answer ends it in lastfmAdvance).
 const asked = lastfmPending?.askedAt;
 if (lastfmPending && (!asked || now - asked < LASTFM_ASK_MS)) return {...view, on: true, sub: 'Opening Last.fm...', disabled: !hasOp('addonAccount')};
 lastfmPending = null;
 return {...view, on: false, sub: account.problem ? accountProblemText(account) : lastfmSends(), disabled: !hasOp('addonAccount')};
}

/* The next step of a connect the listener started, as the add-on gets there. `heard` is true for an add-ons message that
   came after the press: only such a message can say that a step failed, never the list as it was when the switch was
   pressed (a download that failed before, or an add-on that had stopped). */
function lastfmAdvance(heard) {
 if (!lastfmPending) return;
 const addon = serviceAddon('lastfm');
 const state = addon ? addon.state : 'available';
 if (heard && state !== lastfmPending.from) lastfmPending.moved = true;
 const broken = !addon || state === 'invalid' || state === 'failed' || (state === 'available' && addon.problem);
 if (broken) { if (heard && lastfmPending.moved) lastfmPending = null; return; }
 const account = state === 'on' ? addon.account : null;
 if (account?.state === 'signedIn') { lastfmPending = null; return; }
 // The app clears the last problem when it asks, so a problem after the ask is its answer.
 if (heard && account?.state === 'signedOut' && lastfmPending.askedAt && account.problem) { lastfmPending = null; return; }
 if (account?.state === 'signedOut' && !lastfmPending.askedAt && hasOp('addonAccount')) {
  send('addonAccount', {id: addon.id, action: 'signIn'});
  lastfmPending.askedAt = Date.now();
  setTimeout(refreshSettingsSafe, LASTFM_ASK_MS + 50);
  return;
 }
 if (account?.state === 'signingIn' && account.url && hasOp('openAddonSignIn')) {
  if (lastfmOpensItself(addon, account.url)) {
   // `auto`: the host checks the same again, so this page cannot open another address without a click.
   send('openAddonSignIn', {id: addon.id, auto: true});
   lastfmOpened = account.url;
  }
  lastfmPending = null;
 }
}

// The switch, pressed by the listener.
export function lastfmSwitch(trusted) {
 if (trusted !== true) return false;
 const view = lastfmView();
 if (view.disabled || view.busy || view.confirm) return false;
 const addon = serviceAddon('lastfm');
 if (view.on) {
  lastfmPending = null;
  if (addon?.state === 'on' && addon.account?.state === 'signingIn') return addonSignOut(addon.id);
  if (addon && addon.state !== 'off' && addon.state !== 'changed' && addon.state !== 'available') return toggleAddon(addon.id, false);
  refreshSettingsSafe();
  return true;
 }
 lastfmPending = {at: Date.now(), askedAt: 0, from: addon ? addon.state : 'available', moved: false};
 const started = !addon || addon.state === 'available' ? installAddon(view.id) : addon.state !== 'on' ? toggleAddon(addon.id, true) : true;
 if (!started) { lastfmPending = null; return false; }
 lastfmAdvance(false);
 refreshSettingsSafe();
 return true;
}

export function checkAddonUpdates() {
 if (!ADDONS.canCheck || ADDONS.checking || !hasOp('checkAddonUpdates')) return false;
 installingFocusId = null;
 postUninstallFocusId = null;
 addonNotices.clear();
 send('checkAddonUpdates');
 return true;
}

export function openAddonMore(btn, id) {
 const addon = ADDONS.list.find(a => a.id === id);
 if (!btn || !addon) return false;
 if (btn.getAttribute('aria-expanded') === 'true') { closeMenu(true); return true; }
 const label = addon.official === true && SERVICE_LABEL[addon.source] ? SERVICE_LABEL[addon.source] : addon.name;
 const items = addon === serviceAddon('lastfm') ? lastfmView().menu : rowModel(addon, label).menu;
 if (!items.length) return false;
 openMenu(btn, items.map(item => ({...item, icon: ic(item.icon || MENU_ICONS[item.id], 16)})), {align: 'right', kind: 'kit', onPick: (item, trusted) => pickAddonMore(id, item, trusted)});
 return true;
}

export function pickAddonMore(id, item, trusted) {
 switch (item) {
  case 'turnOff': return toggleAddon(id, false);
  case 'update': return installAddon(id);
  case 'reinstall': return installAddon(id);
  case 'connect': return addonSignIn(id, trusted === true);
  case 'disconnect': return askSignOut(id);
  case 'spotifyLibrary': setSpotifyLibrary(!spotifyLibraryChosen()); return true;
  case 'soundcloudHome': setScHome(!scHomeChoice()); return true;
  case 'uninstall': return requestUninstallAddon(id);
  default: return false;
 }
}

export function evictProviderSearchSongs(source = null, keepIds = null) {
 for (const [id, s] of Lib.songs) {
  if (!s || !s.providerSearch) continue;
  if (source && s.providerSource !== source) continue;
  if (keepIds && keepIds.has(id)) continue;
  Lib.songs.delete(id);
 }
}

function clearProviderEntry(entry) {
 if (entry && entry.timer) clearTimeout(entry.timer);
 if (entry?.feed?.timer) clearTimeout(entry.feed.timer);
 // Only a search has `found`, with a time limit of its own.
 if (entry?.found?.timer) clearTimeout(entry.found.timer);
}

/* By source: the last answered search, shown while a newer one loads, and the text waiting for its turn. */
const heldSearches = new Map();
const paces = new Map();
function paceOf(source) {
 if (!paces.has(source)) paces.set(source, pacer(term => { if (canProviderSearch(source)) startProviderSearch(source, term); }));
 return paces.get(source);
}

export function resetProviderSearch() {
 for (const entry of providerSearches.values()) clearProviderEntry(entry);
 for (const pace of paces.values()) pace.reset();
 heldSearches.clear();
 providerSearches.clear();
 lastTyped.clear();
 evictProviderSearchSongs();
}

/* Recent answers by source and query, newest last. Only answers that worked are kept. Their covers keep filling in,
   because a cached answer shares its `art` list with the search that got it. */
const searchCache = new Map();
const cacheKey = (source, term) => source + '\u0000' + term;
function cachedSearch(source, term) {
 const key = cacheKey(source, term), hit = searchCache.get(key);
 if (!hit) return null;
 if (Date.now() - hit.at > SEARCH_CACHE_MS) { searchCache.delete(key); return null; }
 return hit;
}
function cacheSearch(entry) {
 const key = cacheKey(entry.source, entry.term);
 searchCache.delete(key);
 searchCache.set(key, {tracks: entry.tracks, credits: entry.credits, dates: entry.dates, art: entry.art, found: entry.found, answered: entry.answered, at: Date.now()});
 while (searchCache.size > SEARCH_CACHE_SIZE) searchCache.delete(searchCache.keys().next().value);
}

/* The artists, albums and playlists of a search. They have a request and an answer of their own, so the songs never wait
   for them. A kept answer shares this object with its search, so what lands after the songs is kept too. */
const newFound = () => ({state: 'idle', request: null, answered: null, artists: [], collections: [], timer: 0});
function askCatalog(entry) {
 const found = entry.found;
 if (!canCatalogSearch(entry.source)) { found.state = 'idle'; return; }
 const failed = () => {
  found.timer = 0;
  found.request = null;
  found.state = 'failed';
  if (route.name === 'search') renderView({keepFocus: true});
 };
 clearTimeout(found.timer);
 found.request = send('providerSearchCatalog', {source: entry.source, query: entry.term});
 if (found.request === null) return failed();
 found.state = 'loading';
 // The bridge drops a request without a word when there are too many at once, so the page has a time limit too.
 found.timer = setTimeout(() => { if (providerSearches.get(entry.source) === entry) failed(); }, CATALOG_TIMEOUT_MS);
}

/* By source: the text last typed and when, so the pause counts from the last keystroke and not from the song request. */
const lastTyped = new Map();
function catalogWhenIdle(entry) {
 const typed = lastTyped.get(entry.source), left = typed ? typed.at + CATALOG_IDLE_MS - Date.now() : 0;
 // On its way from here on, so a search without songs does not say "No results" before the rest was asked for.
 entry.found.state = 'loading';
 clearTimeout(entry.found.timer);
 entry.found.timer = setTimeout(() => {
  entry.found.timer = 0;
  if (providerSearches.get(entry.source) === entry && lastTyped.get(entry.source)?.term === entry.term) askCatalog(entry);
 }, Math.max(0, Math.min(left, CATALOG_IDLE_MS)));
}

function startProviderSearch(source, term, fresh = false) {
 const before = providerSearches.get(source);
 clearProviderEntry(before);
 if (before?.state === 'done') heldSearches.set(source, before);
 evictProviderSearchSongs(source);
 const hit = fresh ? null : cachedSearch(source, term);
 if (hit) {
  // The user typed on before the artists landed, or they failed: the kept songs show at once and only those are asked for.
  const ask = hit.found.state !== 'done' && canCatalogSearch(source);
  // They count as on their way from the first drawing on, so a kept answer without songs does not say "No results" yet.
  if (ask) hit.found = newFound();
  const kept = {source, term, request: null, tracks: hit.tracks, credits: hit.credits, dates: hit.dates, art: hit.art, found: hit.found, answered: hit.answered, state: 'done', timer: 0};
  providerSearches.set(source, kept);
  if (ask) catalogWhenIdle(kept);
  return;
 }
 const entry = {source, term, request: null, tracks: [], found: newFound(), state: 'loading', timer: 0};
 providerSearches.set(source, entry);
 const failed = () => {
  entry.request = null;
  entry.state = 'failed';
  if (entry.found.request === null) { clearTimeout(entry.found.timer); entry.found.state = 'idle'; }
  paceOf(source).settled();
  if (route.name === 'search') renderView({keepFocus: true});
 };
 entry.request = send('providerSearch', {source, query: term});
 if (entry.request === null) return failed();
 entry.timer = setTimeout(() => { if (providerSearches.get(source) === entry) failed(); }, SEARCH_TIMEOUT_MS);
 if (canCatalogSearch(source)) catalogWhenIdle(entry);
}

export function scheduleProviderSearch(source, raw) {
 if (!canProviderSearch(source)) return;
 const term = String(raw || '').trim();
 if (!term || new TextEncoder().encode(term).length > MAX_QUERY_BYTES) return;
 if (lastTyped.get(source)?.term !== term) lastTyped.set(source, {term, at: Date.now()});
 const cur = providerSearches.get(source), pace = paceOf(source);
 if (cur && cur.term === term) {
  pace.cancel();
  // Typed on and back again before the artists were asked for.
  if (cur.found.state === 'loading' && cur.found.request === null && !cur.found.timer) catalogWhenIdle(cur);
  return;
 }
 // A kept answer is shown at once. It replaces the request on the way, so nothing waits for that one any more.
 if (cachedSearch(source, term)) { pace.cancel(); startProviderSearch(source, term); pace.settled(); return; }
 pace.push(term);
}

export function retryProviderSearch(source, term, sources) {
 const targets = source ? [source] : sources ?? [...providerSearches.keys()];
 let retried = false;
 for (const src of targets) {
  const entry = providerSearches.get(src);
  if (!entry || !entry.term || !canProviderSearch(src)) continue;
  if (term !== undefined && entry.term !== term) continue;
  // The songs are there and only the artists and albums failed: the songs stay, and only the rest is asked for again.
  const foundFailed = entry.state === 'done' && entry.found.state === 'failed' && canCatalogSearch(src);
  if (!source && entry.state !== 'failed' && !foundFailed) continue;
  if (foundFailed) askCatalog(entry);
  else startProviderSearch(src, entry.term, true);
  retried = true;
 }
 if (retried && route.name === 'search') renderView({keepFocus: true});
}

/* The day of each track of an answer, or null, in the order of its tracks. */
const datesOf = payload => Array.isArray(payload.dates) ? payload.dates.slice(0, MAX_RESULTS).map(cleanDate) : [];

export function onProviderSearchResults(payload) {
 if (!payload || typeof payload !== 'object') return;
 const entry = providerSearches.get(payload.source);
 if (!entry || entry.request === null || payload.query_id !== entry.request) return;
 clearTimeout(entry.timer);
 entry.timer = 0;
 entry.request = null;
 entry.answered = payload.query_id;
 entry.art = [];
 evictProviderSearchSongs(payload.source);
 entry.tracks = Array.isArray(payload.tracks) ? payload.tracks.slice(0, MAX_RESULTS) : [];
 entry.credits = Array.isArray(payload.credits) ? payload.credits : [];
 entry.dates = datesOf(payload);
 entry.state = payload.failed === true ? 'failed' : 'done';
 if (entry.state === 'done') cacheSearch(entry);
 else if (payload.problem === 'signedOut') refusedSources.add(payload.source);
 paceOf(payload.source).settled();
 if (route.name === 'search') renderView({keepFocus: true});
}

/* The artists, albums and playlists of the search on screen. An answer to a search the user typed past is dropped: its
   covers are not coming either, so going back to that query asks again. */
export function onProviderSearchCatalog(payload) {
 if (!payload || typeof payload !== 'object') return;
 const entry = providerSearches.get(payload.source), found = entry?.found;
 if (!found || found.request === null || payload.query_id !== found.request) return;
 clearTimeout(found.timer);
 found.timer = 0;
 found.request = null;
 found.answered = payload.query_id;
 found.state = payload.failed === true ? 'failed' : 'done';
 // The host checked them, and the page checks them again.
 found.artists = cleanSearchArtists(payload.source, payload.artists);
 found.collections = cleanSearchCollections(payload.source, payload.collections);
 // Nothing found changes nothing on screen, unless "Searching SoundCloud..." is waiting for this answer.
 const changed = found.state === 'failed' || found.artists.length || found.collections.length || !entry.tracks.length;
 if (changed && route.name === 'search') renderView({keepFocus: true});
}

const text = (v, max = 512) => typeof v === 'string' ? v.trim().slice(0, max) : '';
const count = v => Number.isSafeInteger(v) && v >= 0 ? v : null;
/* A SoundCloud profile or set must be a canonical soundcloud.com address; another source's must be plain HTTPS. */
const pageLink = (source, raw, kind) => {
 if (source === 'soundcloud') return kind === 'artist' ? scUserLink(raw) : scSetLink(raw);
 return typeof raw === 'string' && SAFE_HTTPS.test(raw) ? raw : null;
};
function cleanSearchArtists(source, raw) {
 if (!Array.isArray(raw)) return [];
 return raw.slice(0, MAX_SEARCH_ARTISTS).flatMap(a => {
  const name = text(a?.name), permalink = pageLink(source, a?.permalink, 'artist');
  if (!name || !permalink) return [];
  return [{name, permalink, followers: count(a.followersCount), tracks: count(a.trackCount), verified: a.verified === true, art: null}];
 });
}
function cleanSearchCollections(source, raw) {
 if (!Array.isArray(raw)) return [];
 return raw.slice(0, MAX_SEARCH_COLLECTIONS).flatMap(c => {
  const title = text(c?.title), artist = text(c?.artist), permalink = pageLink(source, c?.permalink, 'collection');
  if (!title || !artist || !permalink || !COLLECTION_KINDS.has(c.kind)) return [];
  const year = typeof c.releaseYear === 'string' && /^\d{4}$/.test(c.releaseYear) ? c.releaseYear : '';
  return [{title, artist, kind: c.kind, permalink, year, total: count(c.trackCount), art: null}];
 });
}

/* The artists, albums and playlists found for `raw` so far, with the covers that arrived. */
export function providerSearchCatalog(source, raw) {
 const entry = providerSearches.get(source);
 if (entry && entry.term === String(raw || '').trim() && entry.found.state === 'done') return entry.found;
 // Until the new artists and albums land, the ones found before stay. The page shows those that match the new text.
 const older = entry?.found.state === 'done' ? entry.found : heldSearches.get(source)?.found;
 return older?.state === 'done' ? {...older, stale: true} : entry?.found || newFound();
}

/* The page's id of a SoundCloud search result. */
export const scSearchId = link => 'sc.search.' + link;

/* Covers of the results shown, as the host gets them. Only the picture of a row or card changes, so the pointer, the focus
   and a drag stay as they are. A song that is not drawn now takes its cover from the entry when it is. */
export function onProviderSearchArt(payload) {
 if (!payload || typeof payload !== 'object' || !Array.isArray(payload.covers)) return;
 const current = providerSearches.get(payload.source);
 const mine = kept => kept.answered === payload.query_id || kept.found.answered === payload.query_id;
 const shown = current && mine(current) ? current : null;
 // A cover can arrive after the user typed on, before the next search went out: it still belongs to the kept answer, so
 // going back to that query shows it. Only the answer on screen changes the page.
 const entry = shown || [...searchCache.entries()]
  .find(([key, kept]) => key.startsWith(payload.source + '\u0000') && mine(kept))?.[1];
 if (!entry) return;
 // Songs and the rest are two answers with an id each: a cover only ever fills in the answer it names.
 const songs = entry.answered === payload.query_id;
 for (const cover of payload.covers.slice(0, MAX_RESULTS)) {
  // An artist's picture or an album's cover: only the picture of its card changes, as for songs.
  if (!songs) {
   const list = cover?.of === 'artist' ? entry.found.artists : cover?.of === 'collection' ? entry.found.collections : [];
   const path = artPath(cover?.art_url), item = list[cover?.index];
   if (!path || !item) continue;
   item.art = path;
   artArrived(path);
   if (!shown) continue;
   for (const el of $$('#view .findCard, .findstage .findCard')) {
    if (el.dataset?.scRef !== item.permalink) continue;
    const art = el.querySelector?.('.art');
    if (!art) continue;
    art.outerHTML = artHtml({art: path});
    watchCover(el.querySelector('.art img'));
    if (!art.querySelector?.('img')) fadeCover(el.querySelector('.art'), art);
   }
   continue;
  }
  const path = artPath(cover?.art_url), track = entry.tracks[cover?.index];
  if (!path || !track) continue;
  entry.art[cover.index] = path;
  artArrived(path);
  if (!shown) continue;
  const id = payload.source === 'soundcloud' ? scSearchId(track.identity?.soundCloud) : Lib.byIdent.get(identKey(track.identity)), s = Lib.songs.get(id);
  if (!s) continue;
  s.art = path;
  for (const el of $$('#view .findRow, #view .findTop, .findstage .findRow, .findstage .findTop')) {
   if (el.dataset?.song !== id) continue;
   const art = el.querySelector?.('.art');
   if (!art) continue;
   art.outerHTML = artHtml(songCover(id));
   watchCover(el.querySelector('.art img'));
   if (!art.querySelector?.('img')) fadeCover(el.querySelector('.art'), art);
  }
 }
}

export function providerSearchTracks(source, raw) {
 const term = String(raw || '').trim();
 const cur = providerSearches.get(source);
 const entry = cur?.state === 'done' ? cur : heldSearches.get(source);
 if (!term || !entry) return [];
 // An answer for other text is marked, so that only its songs that match the new text are shown.
 const stale = entry.term !== term;
 if (source === 'soundcloud') {
  return entry.tracks.flatMap((track, index) => {
   const link = scLink(track?.identity?.soundCloud);
   const title = typeof track?.title === 'string' ? track.title.trim() : '';
   const artist = typeof track?.artist === 'string' ? track.artist.trim() : '';
   if (!link || !title || !artist) return [];
   const album = typeof track.album === 'string' ? track.album.trim() : '';
   const rawMs = +(track.durationMs ?? track.duration_ms);
   const durationMs = Number.isFinite(rawMs) && rawMs > 0 ? Math.min(Math.round(rawMs), 604800000) : 0;
   return [{link, title, artist, album, durationMs, date: entry.dates?.[index] || null, art: entry.art?.[index] || null, stale}];
  });
 }
 return entry.tracks.flatMap((track, index) => {
  const title = typeof track?.title === 'string' ? track.title.trim() : '';
  if (!title) return [];
  const artist = typeof track?.artist === 'string' ? track.artist.trim() : '';
  const album = typeof track?.album === 'string' ? track.album.trim() : '';
  const rawMs = +(track.durationMs ?? track.duration_ms);
  const durationMs = Number.isFinite(rawMs) && rawMs > 0 ? Math.min(Math.round(rawMs), 604800000) : 0;
  const identity = track?.identity && typeof track.identity === 'object' && !Array.isArray(track.identity) ? track.identity : null;
  const rawServiceId = identity && typeof identity[source] === 'string' ? identity[source].trim() : '';
  const idKey = rawServiceId || String(index);
  return [{idKey, serviceId: rawServiceId || null, identity, title, artist, album, durationMs, credits: cleanCredits(entry.credits?.[index]), date: entry.dates?.[index] || null, art: entry.art?.[index] || null, stale}];
 });
}

export function providerSearchStatusHtml(source, raw, singleSource = false) {
 if (!canProviderSearch(source)) return '';
 const term = String(raw || '').trim();
 if (!term) return '';
 const label = sourceInfo(source).label || source;
 if (new TextEncoder().encode(term).length > MAX_QUERY_BYTES) {
  return singleSource ? '<p class="scmsg" role="status">Shorten your search and try again.</p>' : '';
 }
 const entry = providerSearches.get(source);
 if (paces.get(source)?.pending === term) return '<p class="scmsg" role="status">Searching ' + esc(label) + '...</p>';
 if (!entry || entry.term !== term) return '';
 // With no songs, artists or albums may still come: it is too early to say that nothing was found.
 const more = entry.state === 'done' && !entry.tracks.length && entry.found.state === 'loading';
 if (entry.state === 'loading' || more) return '<p class="scmsg" role="status">Searching ' + esc(label) + '...</p>';
 const partly = entry.state === 'done' && entry.found.state === 'failed';
 if (entry.state === 'failed' || partly) {
  // This line is below the results, so it moves none of them.
  const what = partly && entry.tracks.length ? 'Could not load artists and albums from ' : 'Could not reach ';
  return '<p class="scmsg" role="status">' + what + esc(label) + '. <button data-act="providerSearchRetry" data-source="' + esc(source) + '">Try again</button></p>';
 }
 return '';
}

/* The routes of a source's artist and release pages. A SoundCloud route carries the page's address, a Spotify route the bare id. */
const PAGE_ROUTES = {soundcloud: ['scArtist', 'scCollection'], spotify: ['spotifyArtist', 'spotifyAlbum']};
function onScreen(entry, artist) {
 // A Spotify playlist is a collection with a page of its own.
 const playlist = entry.source === 'spotify' && !artist && spotifyId(entry.ref, 'playlist');
 if (playlist) return route.name === 'spotifyPlaylist' && route.id === playlist;
 const name = PAGE_ROUTES[entry.source]?.[artist ? 0 : 1];
 const id = entry.source === 'spotify' ? spotifyId(entry.ref, artist ? 'artist' : 'album') : entry.ref;
 return !!name && route.name === name && route.id === id;
}
/* The page's song for a track of an artist or release page, once the page has drawn it. */
function pageSong(source, track) {
 const link = source === 'soundcloud' && scLink(track?.identity?.soundCloud);
 if (source === 'soundcloud') return link ? Lib.songs.get('sc.browse.' + link) : undefined;
 return track?.identity ? Lib.songs.get(Lib.byIdent.get(identKey(track.identity))) : undefined;
}
/* The host plays an add-on's song only while it remembers the page that listed it, and it remembers about 5000 songs. Older
   Spotify pages are let go before that and load again when they are opened. The add-on answers those from memory. */
const MAX_SPOTIFY_PAGES = 12;
/* For Home's Spotify shelves: `signin` goes up when a Spotify sign-in ends (a sign-out, Turn off or Uninstall, not a check).
   `refusedIn` is the round in which Spotify last refused the sign-in or asked Banana to wait for an artist page, whichever
   page asked and whether or not Home was open. `waitSince` is when it asked to wait, or 0 when it refused the sign-in.
   `following`: this Banana follows a Listen together session, whose songs it looks up with the same Spotify limit.
   `home`: the artists Home's shelves are made of, three at most, whose pages stay while there is room. */
export const SPOTIFY_BROWSE = {signin: 0, refusedIn: null, waitSince: 0, following: false, home: []};
/* From the Listen together panel (assets/listen/panel.js). While a session is followed, Home's artist shelves and the covers of
   playlists ask Spotify for nothing more. What is loaded stays, and the rest is asked for once the session is over. */
export function followSession(on) {
 if (SPOTIFY_BROWSE.following === (on === true)) return;
 SPOTIFY_BROWSE.following = on === true;
 if (route.name === 'home') renderView({keepFocus: true});
 if (!SPOTIFY_BROWSE.following) wantSpotifyCovers();
}
/* Whether Home is open with its Spotify shelves, which are made of artist pages. */
const homeWaits = entry => entry.source === 'spotify' && route.name === 'home';
/* The round of the Spotify sign-in now: the add-on, the account's name and `signin`. Null while Spotify pages can't open. */
export function spotifyBrowseRound() {
 const addon = browseAddonFor('spotify');
 return addon ? addon.id + '\u0000' + (addon.account?.display || '') + '\u0000' + SPOTIFY_BROWSE.signin : null;
}
export function dropPages(source, keep = 0) {
 // The playlist a Play is still reading stays, or the Play would end with the songs that came so far.
 const playing = keep ? RUN.run?.ref : null;
 const held = [providerArtists, providerCollections].flatMap(map => [...map].filter(([, e]) => e.source === source && !(playing && e.ref === playing)).map(([key, e]) => ({map, key, e})));
 // Home's own artist pages go last: they are often the oldest, and its shelves would load again after a few other pages.
 const home = new Set(SPOTIFY_BROWSE.home);
 held.sort((a, b) => home.has(a.e.ref) - home.has(b.e.ref) || a.e.at - b.e.at);
 for (const {map, key, e} of held.slice(0, Math.max(0, held.length - keep))) { clearProviderEntry(e); map.delete(key); }
}
/* The pages of the Spotify account's playlists belong to that account and to the listener's choice to show its library: when
   either goes, they go, so a private playlist is never shown again from memory. */
export function dropSpotifyPlaylistPages() {
 for (const [key, e] of providerCollections) if (e.source === 'spotify' && spotifyId(e.ref, 'playlist')) { clearProviderEntry(e); providerCollections.delete(key); }
 if (route.name === 'spotifyPlaylist') renderView({keepFocus: true});
}
/* For the covers of playlists (spotifyCovers.js). Whether a Spotify page, or more of a list on one, is on its way. */
export const spotifyPagesLoading = () => feedOwners().some(e => e.source === 'spotify' && (e.state === 'loading' || e.feed?.state === 'loading'));
let pagesAsked = 0;

function browseKey(source, ref) {
 return String(source || '') + '\0' + String(ref || '').trim();
}

export function resetProviderBrowse() {
 for (const entry of providerArtists.values()) clearProviderEntry(entry);
 for (const entry of providerCollections.values()) clearProviderEntry(entry);
 providerArtists.clear();
 providerCollections.clear();
}

export function providerArtistState(source, ref) {
 return providerArtists.get(browseKey(source, ref)) || null;
}

export function providerCollectionState(source, ref) {
 return providerCollections.get(browseKey(source, ref)) || null;
}

/* `shelf`: Home asks for the page by itself, for a shelf. Such a page waits out a service's slow-down in the host; one the
   listener opens, or a Try again, goes to the add-on. */
export function requestProviderArtist(source, rawRef, force = false, shelf = false) {
 const ref = String(rawRef || '').trim();
 if (!canProviderBrowse(source) || !ref || new TextEncoder().encode(ref).length > MAX_REF_BYTES) return null;
 const key = browseKey(source, ref);
 const existing = providerArtists.get(key);
 if (!force && existing && (existing.state === 'loading' || existing.state === 'done')) return existing;
 clearProviderEntry(existing);
 const request = send('providerArtist', shelf ? {source, ref, shelf: true} : {source, ref});
 const entry = {
  source,
  ref,
  request,
  state: request === null ? 'failed' : 'loading',
  artist: null,
  tracks: [],
  collections: [],
  credits: [],
  problem: null,
  at: ++pagesAsked,
  timer: 0
 };
 providerArtists.set(key, entry);
 if (source === 'spotify') dropPages(source, MAX_SPOTIFY_PAGES);
 if (request !== null) {
  entry.timer = setTimeout(() => {
   if (providerArtists.get(key) !== entry || entry.request !== request) return;
   entry.request = null;
   entry.state = 'failed';
   entry.problem = 'timedOut';
   // As for an answer: Home's Spotify shelves wait for this page, and go on to the next artist without it.
   if (onScreen(entry, true) || homeWaits(entry)) renderView({keepFocus: true});
  }, SEARCH_TIMEOUT_MS);
 }
 return entry;
}

export function requestProviderCollection(source, rawRef, force = false) {
 const ref = String(rawRef || '').trim();
 if (!canProviderBrowse(source) || !ref || new TextEncoder().encode(ref).length > MAX_REF_BYTES) return null;
 const key = browseKey(source, ref);
 const existing = providerCollections.get(key);
 if (!force && existing && (existing.state === 'loading' || existing.state === 'done')) return existing;
 clearProviderEntry(existing);
 const request = send('providerCollection', {source, ref});
 const entry = {
  source,
  ref,
  request,
  state: request === null ? 'failed' : 'loading',
  collection: null,
  tracks: [],
  credits: [],
  problem: null,
  at: ++pagesAsked,
  timer: 0
 };
 providerCollections.set(key, entry);
 if (source === 'spotify') dropPages(source, MAX_SPOTIFY_PAGES);
 if (request !== null) {
  entry.timer = setTimeout(() => {
   if (providerCollections.get(key) !== entry || entry.request !== request) return;
   entry.request = null;
   entry.state = 'failed';
   entry.problem = 'timedOut';
   if (onScreen(entry, false)) renderView({keepFocus: true});
  }, SEARCH_TIMEOUT_MS);
 }
 return entry;
}

/* All of an artist's tracks, newest first, or all the songs of an album or playlist in its own order, a page at a time. Each page is
   asked for with the cursor the one before named, so a big catalog never loads at once. A page keeps its own pictures, which the
   host numbers from 1 like any artist page. The list hangs on the page's entry (the artist's, or the release's), found by its link. */
const MAX_FEED_PAGES = 40;

const feedOwner = (source, ref) => providerArtists.get(browseKey(source, ref)) || providerCollections.get(browseKey(source, ref)) || null;
const feedOwners = () => [...providerArtists.values(), ...providerCollections.values()];
const showingFeed = ref => ((route.name === 'scArtist' || route.name === 'scCollection') && route.id === ref) || (route.name === 'spotifyPlaylist' && spotifyId(ref, 'playlist') === route.id);

export function providerFeedState(source, ref) {
 return feedOwner(source, ref)?.feed || null;
}

/* The feed names another page and the page limit has not been reached. A list that names one beyond the limit is cut short
   on purpose, and says so, instead of offering a button that would do nothing. */
export const feedHasMore = feed => !!feed && !!feed.next && feed.pages.length < MAX_FEED_PAGES;
export const feedCapped = feed => !!feed && !!feed.next && feed.pages.length >= MAX_FEED_PAGES;

/* SoundCloud's pages are often empty of songs and name a next one. While no page has held a song the list reads on by itself,
   so the page can say in the end that there is none: the first few at once and the others one a second, as long as the page
   is open. */
const EMPTY_PAGES_AT_ONCE = 3;
const FEED_PACE_MS = 1000;
export function readOnEmptyFeed(source, ref) {
 const feed = providerFeedState(source, ref);
 if (!feed || feed.state !== 'ready' || !feedHasMore(feed) || feed.timer) return;
 if (feed.pages.length <= EMPTY_PAGES_AT_ONCE) { requestProviderArtistTracks(source, ref); return; }
 feed.timer = setTimeout(() => {
  feed.timer = 0;
  if (providerFeedState(source, ref) !== feed || feed.state !== 'ready' || !showingFeed(ref)) return;
  requestProviderArtistTracks(source, ref);
  if (feed.state !== 'loading') renderView({keepFocus: true});
 }, FEED_PACE_MS);
 feed.timer.unref?.();
}

/* `fromTop` reads the list from its first page again, while the pages that came stay. */
export function requestProviderArtistTracks(source, rawRef, fromTop = false) {
 const ref = String(rawRef || '').trim();
 const entry = feedOwner(source, ref);
 if (!entry || entry.state !== 'done' || !canBrowseTracks(source)) return null;
 const feed = entry.feed || (entry.feed = {state: 'idle', pages: [], next: null, partial: false, request: null, timer: 0});
 if (feed.state === 'loading') return feed;
 // A read from the top whose first page failed starts at the top again.
 if (feed.skip > 0 && !feed.next) fromTop = true;
 // Everything is here once a page names no next one, and a catalog stops growing at the page limit.
 if (!fromTop && feed.pages.length && !feedHasMore(feed)) return feed;
 const cursor = feed.pages.length && !fromTop ? feed.next : null;
 clearTimeout(feed.timer);
 feed.timer = 0;
 const request = send('providerArtistTracks', cursor ? {source, ref, cursor} : {source, ref});
 feed.request = request;
 feed.asked = !!cursor;
 feed.problem = null;
 feed.state = request === null ? 'failed' : 'loading';
 if (request !== null) {
  feed.timer = setTimeout(() => {
   if (entry.feed !== feed || feed.request !== request) return;
   feed.request = null;
   feed.state = 'failed';
   feed.problem = 'timedOut';
   if (showingFeed(ref)) renderView({keepFocus: true});
   runBus.wake();
  }, SEARCH_TIMEOUT_MS);
 }
 return feed;
}

export function onProviderArtistTracks(payload) {
 if (!payload || typeof payload !== 'object') return;
 const entry = feedOwners().find(
  e => e.source === payload.source && e.feed && e.feed.request !== null && e.feed.request === payload.query_id
 );
 if (!entry) return;
 const feed = entry.feed;
 if (feed.timer) clearTimeout(feed.timer);
 feed.timer = 0;
 feed.request = null;
 const tracks = Array.isArray(payload.tracks) ? payload.tracks.slice(0, MAX_RESULTS) : [];
 const failed = payload.failed === true || !Array.isArray(payload.tracks);
 const problem = failed && PAGE_PROBLEMS.has(payload.problem) ? payload.problem : null;
 if (failed && problem === 'notFound' && feed.asked && !feed.restarted && entry.source === 'spotify') {
  // The add-on no longer knows that place in the list (it restarted, or many lists were read since). The list is read from
  // the top again, once, passing over the pages that are here already.
  Object.assign(feed, {state: 'idle', restarted: true, skip: feed.pages.length, next: null});
  requestProviderArtistTracks(entry.source, entry.ref, true);
 } else if (failed) {
  feed.state = 'failed';
  feed.problem = problem;
  // Retry waits for a click, so a place lost after it may start the list again once more.
  feed.restarted = false;
 } else if (feed.skip > 0) {
  feed.skip -= 1;
  feed.next = typeof payload.next === 'string' && payload.next ? payload.next : null;
  feed.state = 'idle';
  // The list got shorter since: what came is all there is.
  if (!feed.next || !requestProviderArtistTracks(entry.source, entry.ref)) Object.assign(feed, {state: 'ready', skip: 0});
 } else {
  // A later page that came back shows places work again, so one lost after this may start the list again once more.
  if (feed.asked) feed.restarted = false;
  feed.pages.push({answered: payload.query_id, tracks, dates: datesOf(payload), art: []});
  // A page may hold no tracks and still have more after it (SoundCloud's own pages are often empty), so only a missing cursor ends the list. The next page waits for a click.
  feed.next = typeof payload.next === 'string' && payload.next ? payload.next : null;
  // Some tracks were left out (the add-on could not list them, or they did not fit one message): the list says so at its end.
  if (payload.partial === true) feed.partial = true;
  feed.state = 'ready';
 }
 if (showingFeed(entry.ref)) renderView({keepFocus: true});
 if (entry.source === 'spotify') onSpotifyPlaylistPage(entry.ref);
 runBus.wake();
}

export function onProviderArtist(payload) {
 if (!payload || typeof payload !== 'object') return;
 const entry = [...providerArtists.values()].find(
  e => e.source === payload.source && e.request !== null && e.request === payload.query_id
 );
 if (!entry) return;
 clearProviderEntry(entry);
 entry.timer = 0;
 entry.request = null;
 if (payload.failed === true || !payload.artist || typeof payload.artist !== 'object') {
  entry.artist = null;
  entry.tracks = [];
  entry.collections = [];
  entry.problem = PAGE_PROBLEMS.has(payload.problem) ? payload.problem : null;
  entry.state = 'failed';
  if (entry.source === 'spotify' && (entry.problem === 'rateLimited' || entry.problem === 'signedOut')) {
   const round = spotifyBrowseRound(), refused = SPOTIFY_BROWSE.refusedIn === round && !SPOTIFY_BROWSE.waitSince;
   // A refused sign-in stays refused when another page is asked to wait.
   Object.assign(SPOTIFY_BROWSE, {refusedIn: round, waitSince: entry.problem === 'rateLimited' && !refused ? Date.now() : 0});
  }
 } else {
  entry.artist = payload.artist;
  entry.tracks = Array.isArray(payload.tracks) ? payload.tracks.slice(0, MAX_RESULTS) : [];
  entry.collections = Array.isArray(payload.collections) ? payload.collections.slice(0, MAX_RESULTS + MAX_APPEARS_ON) : [];
  entry.credits = Array.isArray(payload.credits) ? payload.credits : [];
  entry.dates = datesOf(payload);
  entry.answered = payload.query_id;
  entry.art = [];
  entry.state = 'done';
 }
 // Home's Spotify shelves are made of artist pages too.
 if (onScreen(entry, true) || homeWaits(entry)) renderView({keepFocus: true});
}

export function onProviderCollection(payload) {
 if (!payload || typeof payload !== 'object' || onSpotifyCover(payload)) return;
 const entry = [...providerCollections.values()].find(
  e => e.source === payload.source && e.request !== null && e.request === payload.query_id
 );
 if (!entry) return;
 clearProviderEntry(entry);
 entry.timer = 0;
 entry.request = null;
 if (payload.failed === true || !payload.collection || typeof payload.collection !== 'object') {
  entry.collection = null;
  entry.tracks = [];
  entry.problem = PAGE_PROBLEMS.has(payload.problem) ? payload.problem : null;
  entry.state = 'failed';
 } else {
  entry.collection = payload.collection;
  entry.tracks = Array.isArray(payload.tracks) ? payload.tracks.slice(0, MAX_RESULTS) : [];
  entry.credits = Array.isArray(payload.credits) ? payload.credits : [];
  entry.dates = datesOf(payload);
  entry.answered = payload.query_id;
  entry.art = [];
  entry.state = 'done';
 }
 if (onScreen(entry, false)) renderView({keepFocus: true});
}

/* The pictures of one page of an artist's tracks: `index` 1 is its first track, and each place on the page is named `p<query>.<index>`. */
function feedArt(entry, page, covers) {
 const shown = showingFeed(entry.ref);
 for (const cover of covers.slice(0, 1 + MAX_RESULTS)) {
  const path = artPath(cover?.art_url), index = cover?.index;
  if (!path || !Number.isInteger(index) || index < 1) continue;
  page.art[index] = path;
  artArrived(path);
  const link = scLink(page.tracks[index - 1]?.identity?.soundCloud);
  const song = link && Lib.songs.get('sc.browse.' + link);
  if (song) song.art = path;
  if (!shown) continue;
  for (const art of $$('#view [data-scart="p' + page.answered + '.' + index + '"] > .art')) {
   art.innerHTML = '<img alt="" src="' + esc(path) + '" data-tint-src>';
   watchCover(art.querySelector('img'));
  }
 }
 // A Spotify playlist's rows take their song's picture when drawn again, once for the covers that come together.
 if (shown && entry.source === 'spotify' && !feedArtTimer) {
  // Whichever Spotify playlist is open by then: another one opened meanwhile gets its covers drawn too.
  feedArtTimer = setTimeout(() => { feedArtTimer = 0; if (route.name === 'spotifyPlaylist') renderView({keepFocus: true}); }, 120);
  feedArtTimer.unref?.();
 }
}
let feedArtTimer = 0;

let homeArtTimer = 0;
function homeArt() {
 if (homeArtTimer) return;
 homeArtTimer = setTimeout(() => { homeArtTimer = 0; if (route.name === 'home') renderView({keepFocus: true}); }, 120);
 homeArtTimer.unref?.();
}
/* Pictures of an artist or release page, as the host gets them. `index` is the place on the page: 0 is its own picture,
   then the tracks, then an artist's releases, then the artist's banner. Only the picture changes, so focus, the pointer and an open menu stay. */
export function onProviderBrowseArt(payload) {
 if (!payload || typeof payload !== 'object' || !Array.isArray(payload.covers)) return;
 if (onScHomeArt(payload) || onSpotifyLikesArt(payload) || onSpotifyPlaylistsArt(payload) || onSpotifyCoverArt(payload)) return;
 // The account's lists and an artist's page also give SoundCloud on Home its pictures.
 if (payload.source === 'soundcloud') scHomeMoved();
 if (onScLibraryArt(payload)) return;
 const page = feedOwners().flatMap(e => (e.feed?.pages || []).map(p => ({e, p}))).find(({e, p}) => e.source === payload.source && p.answered === payload.query_id);
 if (page) return feedArt(page.e, page.p, payload.covers);
 const holds = e => e.source === payload.source && e.state === 'done' && e.answered === payload.query_id;
 const artist = [...providerArtists.values()].find(holds);
 const entry = artist || [...providerCollections.values()].find(holds);
 if (!entry) return;
 const shown = onScreen(entry, !!artist);
 // The covers of an artist's releases are on Home's Spotify shelves as well: Home is drawn again with them.
 if (artist && entry.source === 'spotify' && route.name === 'home') homeArt();
 for (const cover of payload.covers.slice(0, 2 + 2 * MAX_RESULTS + MAX_APPEARS_ON)) {
  const path = artPath(cover?.art_url), index = cover?.index;
  if (!path || !Number.isInteger(index) || index < 0) continue;
  entry.art[index] = path;
  artArrived(path);
  if (artist && index === bannerIndex(entry)) { if (shown) renderView({keepFocus: true}); continue; }
  const playlist = index === 0 && !artist && entry.source === 'spotify' && spotifyId(entry.ref, 'playlist');
  if (playlist) noteSpotifyPlaylistCover(playlist, path);
  const song = pageSong(entry.source, entry.tracks[index - 1]);
  if (song) song.art = path;
  if (!shown) continue;
  // A Spotify song sits in the same rows as an Apple or library song, which name the song and not the place.
  if (song && entry.source === 'spotify') {
   for (const el of $$('#view [data-song]')) {
    const art = el.dataset?.song === song.id && el.querySelector?.('.art');
    if (!art) continue;
    art.outerHTML = artHtml(songCover(song.id));
    watchCover(el.querySelector('.art img'));
   }
   continue;
  }
  for (const art of $$('#view [data-scart="' + index + '"] > .art')) {
   // A playlist's page may show four songs' covers until its own picture comes, which fills the whole place.
   art.classList.remove('quad');
   art.innerHTML = '<img alt="" src="' + esc(path) + '" data-tint-src>';
   watchCover(art.querySelector('img'));
  }
 }
}
