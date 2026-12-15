import { app, protocol } from 'electron';
import { readFile, realpath } from 'node:fs/promises';
import path from 'node:path';
import { ENTRY_FILE, PRIVILEGED_SCHEMES, SECURITY_HEADERS, resolveRequest } from './config.mjs';

// Must run before app is ready.
export function registerAppScheme() {
  protocol.registerSchemesAsPrivileged(PRIVILEGED_SCHEMES.map(entry => ({
    scheme: entry.scheme,
    privileges: { ...entry.privileges },
  })));
}

// Serves the single entry page from memory at app://banana/. Throws if the entry is not
// exactly <appRoot>/ui/Banana-07.html after resolving links.
export async function installAppProtocol(ses) {
  const appRoot = app.getAppPath();
  const uiRoot = await realpath(path.join(appRoot, 'ui'));
  const entryFile = await realpath(path.join(uiRoot, ENTRY_FILE));
  if (path.relative(uiRoot, entryFile) !== ENTRY_FILE) {
    throw new Error('UI entry escapes the ui directory.');
  }
  // Read once; nothing touches the filesystem per request.
  const entryBytes = await readFile(entryFile);

  ses.protocol.handle('app', request => {
    const { status, body } = resolveRequest(request.method, request.url);
    const headers = { ...SECURITY_HEADERS };
    if (status === 200 && body === 'entry') {
      headers['Content-Type'] = 'text/html; charset=utf-8';
      return new Response(entryBytes, { status, headers });
    }
    return new Response(null, { status, headers });
  });
}
