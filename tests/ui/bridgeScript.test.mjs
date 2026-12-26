// The real bridge.js, run the way the app injects it: the file is a function, and Rust ends the script with the call that
// passes the page's origin (BRIDGE_INIT_SCRIPT in crates/banana-ipc/src/bridge.rs; its test pins that call).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const source = fs.readFileSync(new URL('../../crates/banana-ipc/src/bridge.js', import.meta.url), 'utf8');
/** The page's origin on Windows and on macOS. */
const ORIGINS = ['https://banana.localhost', 'banana://localhost'];

/** A page of `pageOrigin` with the script of an app built for `appOrigin`: its window, and the messages it posted. */
function inject(appOrigin, pageOrigin) {
  const posted = [];
  const window = vm.createContext({ location: { origin: pageOrigin }, ipc: { postMessage: text => posted.push(JSON.parse(text)) } });
  window.window = window;
  vm.runInContext(`${source}(${JSON.stringify(appOrigin)});\n`, window);
  return { window, posted };
}

test('a page on its own origin gets the bridge, on Windows and on macOS', () => {
  for (const origin of ORIGINS) {
    const { window, posted } = inject(origin, origin);
    assert.equal(typeof window.banana, 'object', origin);
    assert.ok(Object.isFrozen(window.banana));
    assert.equal(window.banana.requestSettings(), 1);
    assert.equal(window.banana.windowTheme({ light: false }), 2);
    assert.deepEqual(posted, [
      { v: 1, id: 1, sender: 'ui', op: 'requestSettings', payload: {} },
      { v: 1, id: 2, sender: 'ui', op: 'windowTheme', payload: { light: false } }
    ], origin);
    const heard = [];
    window.banana.onMessage(message => heard.push(message));
    window.__bananaReceive({ op: 'settings' });
    assert.deepEqual(heard, [{ op: 'settings' }], origin);
  }
});

test('a page on any other origin gets no bridge, the other system\'s origin included', () => {
  for (const origin of ORIGINS) {
    const strangers = ['https://banana.localhost.evil.com', 'http://banana.localhost', 'banana://evil.com', 'https://example.com', 'null', ''];
    for (const page of [...ORIGINS.filter(o => o !== origin), ...strangers]) {
      const { window, posted } = inject(origin, page);
      assert.equal('banana' in window, false, `${page} in an app built for ${origin}`);
      assert.equal('__bananaReceive' in window, false, page);
      assert.deepEqual(posted, []);
    }
  }
});
