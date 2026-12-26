// Minimal stand-ins for the browser so the page modules can be imported in Node and their string
// renderers run. Not a test file itself: the test files install it before importing ui/js modules.
/* The page asks for these again whenever a host message arrives and enough time has passed without an answer, so whether a test
   sees one depends on how fast the PC is. They stay out of `calls` unless a test
   asks for them with `retried`. */
const RETRIED = new Set(['requestLibrary', 'requestSettings']);
export function installEnv({retried = false} = {}) {
  const calls = [];
  const elements = new Map();
  const element = () => ({
    innerHTML: '', outerHTML: '', textContent: '', value: '', hidden: false, open: false, disabled: false, dataset: {},
    style: { setProperty() {}, removeProperty() {} },
    classList: { toggle() {}, contains: () => false, add() {}, remove() {} },
    setAttribute() {}, removeAttribute() {}, getAttribute: () => null, addEventListener() {}, focus() {},
    querySelector: () => null, querySelectorAll: () => [], getBoundingClientRect: () => ({ left: 0, right: 0, top: 0, bottom: 0 }),
    showModal() { this.open = true; }, close() { this.open = false; }
  });
  // <html> keeps its classes, so tests can see what the page toggles on it.
  const classes = new Set();
  const documentElement = element();
  documentElement.classList = {
    toggle(c, on) { const v = on === undefined ? !classes.has(c) : !!on; if (v) classes.add(c); else classes.delete(c); return v; },
    contains: c => classes.has(c), add: c => { classes.add(c); }, remove: c => { classes.delete(c); }
  };
  globalThis.document = {
    querySelector: s => { if (!elements.has(s)) elements.set(s, element()); return elements.get(s); },
    querySelectorAll: () => [], addEventListener() {}, createElement: element,
    documentElement, activeElement: null, body: { contains: () => false }, title: ''
  };
  const memory = new Map(), session = new Map();
  globalThis.localStorage = { getItem: k => memory.get(k) ?? null, setItem: (k, v) => memory.set(k, String(v)), removeItem: k => memory.delete(k) };
  globalThis.sessionStorage = { getItem: k => session.get(k) ?? null, setItem: (k, v) => session.set(k, String(v)), removeItem: k => session.delete(k) };
  // Media queries start false; os.set(query, bool) flips one and tells its listeners, as the OS would.
  const media = new Map();
  const mq = q => { if (!media.has(q)) media.set(q, { matches: false, listeners: new Set() }); return media.get(q); };
  globalThis.matchMedia = q => ({ get matches() { return mq(q).matches; }, addEventListener(_t, f) { mq(q).listeners.add(f); }, removeEventListener(_t, f) { mq(q).listeners.delete(f); } });
  const os = { set(q, v) { const m = mq(q); m.matches = !!v; for (const f of m.listeners) f({ matches: m.matches }); } };
  globalThis.CSS = { escape: s => String(s) };
  globalThis.getComputedStyle = () => ({ paddingLeft: '40px' });
  globalThis.requestAnimationFrame = () => 0;
  globalThis.cancelAnimationFrame = () => {};
  globalThis.getSelection = () => ({ removeAllRanges() {}, addRange() {}, selectAllChildren() {} });
  // A recording host bridge: every operation exists and records its payload.
  const bridge = new Proxy({ onMessage() {} }, {
    get: (target, op) => op in target ? target[op] : payload => { if (retried || !RETRIED.has(op)) calls.push([op, payload]); return op === 'search' ? 1 : null; }
  });
  globalThis.window = { banana: bridge };
  // The page reads the system from navigator, where Node answers with the one the tests run on. They see Windows everywhere;
  // onMac is for the ones about the Mac.
  setNavigator({ platform: 'Win32' });
  // The page reports a failed host message with console.warn; a test must see it, not pass over it.
  const warn = console.warn;
  console.warn = (...args) => { warn(...args); throw new Error('page warning: ' + args.join(' ')); };
  return {
    calls, os, classes,
    take: () => calls.splice(0),
    el: s => document.querySelector(s)
  };
}

const setNavigator = value => Object.defineProperty(globalThis, 'navigator', { value, configurable: true, writable: true });
// Runs fn, which must not be async, with the page on a Mac, then puts the system back.
export function onMac(fn) {
  const before = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  setNavigator({ platform: 'MacIntel' });
  try { return fn(); } finally { Object.defineProperty(globalThis, 'navigator', before); }
}

// The page sends a list in messages of many songs. This gives one [op, { track }] per song, in the order they play. The songs
// before the clicked one, which only the next rounds of Repeat all play, are in earlierSongs.
export const eachSong = calls => songsOf(calls.filter(([, p]) => !p?.earlier));
export const earlierSongs = calls => songsOf(calls.filter(([, p]) => p?.earlier === true)).map(([, p]) => p.track);
const songsOf = calls => calls.flatMap(([op, p]) => p && Array.isArray(p.tracks) ? p.tracks.map(track => [op, { track }]) : [[op, p]]);

const hex = n => n.toString(16).padStart(32, '0');
// A local library as the host sends it. `visible` trims an album's songIds to a prefix, as the host does
// when an album is too long for one page; every song still arrives.
export function localLibrary(albums, extra = {}) {
  const artists = [{ id: 'ar.one', name: 'Artist One', avatar: ['#111111', '#222222', '#333333'] }];
  const songs = [], out = [];
  let k = 0;
  for (const { id, size, visible = size, title = id } of albums) {
    const ids = [];
    for (let i = 0; i < size; i++) { const sid = 'l.' + hex(++k); ids.push(sid); songs.push({ id: sid, title: 'Song ' + k, artistId: 'ar.one', albumId: id, durationMs: 180000, identity: { local: sid } }); }
    out.push({ id, title, artistId: 'ar.one', released: '2020-01-01', genre: 'Rock', added: '2026-01-01', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ids.slice(0, visible), collection: true });
  }
  return { local: true, artists, albums: out, songs, playlists: [], ...extra };
}
export const localId = n => 'l.' + hex(n);
