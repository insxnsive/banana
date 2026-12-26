# Add-ons

An add-on is an optional provider that Banana does not ship. It lives in its own repository. The user installs an official one with a button in Settings, or any add-on by copying its folder. Banana holds only the interface: how it finds, installs and checks add-ons, starts them in a sandbox and talks to them. With no add-on installed, Banana starts no add-on process, writes no add-on file and makes no network request for add-ons. Settings only offers the official ones.

The code is in `crates/banana-addon` (manifest, discovery, saved choices, protocol, track checks, and `catalog.rs` with the official add-ons and their release checks), `crates/banana-win32/src/sandbox.rs` (the AppContainer), `crates/banana-desktop/src/addons.rs` (the supervisor on the core thread) and `crates/banana-desktop/src/addons/install.rs` (download and install).

## Where add-ons live

```
%LOCALAPPDATA%\Banana\addons\
  <id>\
    addon.json        the manifest (required)
    <files>           the add-on's own files, for example bin\my-addon.exe
%LOCALAPPDATA%\Banana\addons.json   which add-ons are on, with the pinned hash of each,
                                    which ones were ever on (so they may have a sandbox), and the
                                    hash of each official add-on that Banana installed itself
```

- The folder name must equal the manifest's `id`. Loose files and folders without a manifest are ignored.
- Banana reads at most 16 add-on folders, in name order. Any more are listed as invalid.
- Banana never changes a file inside an add-on folder. It only adds a read permission for the add-on's own sandbox. Install, update and uninstall replace or delete the folder as a whole.
- Folders whose names start with `.install-`, `.old-` or `.removed-` are Banana's own temporary folders. At the next start an `.old-` folder goes back when an update was cut off before the new one took its place. Once the new one is in, the manifest of the old one is deleted first, so a copy that is still in use never comes back. Any others left over are deleted.

## Installing an official add-on

Banana has a built-in list of the add-ons it can install:

| id | Repository | Source |
|---|---|---|
| `soundcloud-web` | `banana-music/banana-soundcloud` | `soundcloud` |
| `spotify-librespot` | `banana-music/banana-spotify` | `spotify` |
| `lastfm` | `banana-music/banana-lastfm` | `lastfm` |

The page names an add-on by id only. No repository or address comes from the page. An install or update runs only when the user clicks Install or Update on the Spotify or SoundCloud row of Settings > Accounts, or the Last.fm row of Settings > Integrations. The only other network use is the update check described below. One install runs at a time, on its own thread:

1. Banana asks `github.com/<repo>/releases/latest` where the newest release is, and takes the tag from the redirect. It does not use GitHub's API, which answers only 60 anonymous requests an hour from one IP address. It says nothing about itself beyond the user agent `Banana`. A repository without a release shows `notPublished`, which is a normal state.
2. It downloads the file list `banana-addon.json` and its signature, and checks the signature with the key built into Banana before it reads the list.
3. It stops here when there is nothing to do: every listed file is already installed with the listed content, or the installed version is later than the release's. An install never goes back to an older version. A release below the add-on's lowest allowed version in Banana's catalog (`Official::min_version`: 0.2.0 for SoundCloud; 0.1.0, its first release, for Spotify) is refused as `tooOld` before any add-on file is downloaded, so an older signed release served as the newest is never freshly installed or used as a downgrade. An add-on already on disk keeps working, and its running process is not stopped by that refusal.
4. It downloads each listed file into a temporary folder, checking its size and SHA-256 as it arrives.
5. It checks that folder like any add-on. The manifest's id, version and source must match the list and Banana's own entry. A manifest that matches the signed list but that this Banana cannot read (a newer schema, a capability or field it does not know) ends in `newerSchema`, shown as "Needs a newer version of Banana", and nothing is replaced.
6. It stops the add-on if it runs, moves the old folder aside and moves the new one into place. If the move fails, the old folder is put back.

Release files are fetched over HTTPS from the repository's release addresses, with at most 3 redirects, each to `github.com`, `objects.githubusercontent.com` or `release-assets.githubusercontent.com`. Banana gives up after 15 seconds without a connection, 60 seconds without data or 10 minutes in all.

### What an install turns on

Clicking **Install** on an official add-on that is not installed also turns it on, and clicking **Update** on one that was on keeps it on. Banana does this only after the signature, size, SHA-256 and manifest checks above have passed, only for an official id, and only for that click. It pins the new executable's hash in `addons.json` the way turning an add-on on does. An update of an add-on that was off leaves it off. Files that change any other way (edited by hand, replaced by something else) still show `changed` at the next start and do not run until the user turns the add-on on again. A manual add-on, one copied in by hand, is never turned on by an install.

An official id in Banana's list does not prove that a folder is the official add-on, because anyone can copy a folder with that id. So after an install or update passes its checks, Banana saves two hashes from the signed list under `verified` in `addons.json`, whether or not the install turned the add-on on: the executable's, and one digest of every file's path and SHA-256. Uninstall removes them.

Every time the add-on starts, before its process exists, Banana reads every file in its folder again. It counts as installed from a signed release (`Addons::is_verified`) only if that folder held exactly those files, none changed, missing or added, and the pinned hash is the recorded executable's. A library put beside the program is enough to fail, because Windows would load it with the program. So are a file the add-on or anything else wrote into its folder later (the sandbox only lets the add-on read it), a folder copied in by hand, and an add-on installed before Banana kept this record. Such an add-on still starts as long as its executable matches the pin. Files changed while it is running are checked at the next start.

**Reinstall** is how an existing install gets the record; the row offers it for a working official add-on that has none. When the folder holds exactly the newest release's files, and no others, Banana records it without downloading them again and restarts the add-on. Otherwise it replaces the folder with a fresh download. A version on disk later than the newest release is left alone and gets no record. A copied official id keeps that service's row in Settings, because it takes the add-on's place, and the row says **Not from Banana** in every state, before it is turned on too. The one exception is an add-on Banana did install that can no longer be loaded, such as after a virus scanner took its program: it keeps the plain name, because it cannot start until its files are back, and they are checked again then. Anything reserved for the official add-on, such as being handed a sign-in session or having Banana open its Spotify or Last.fm sign-in address on its own, must ask `is_verified`, not the id.

When there was nothing to do, the add-on gets the notice `upToDate`. A failed install leaves what was there before and puts the reason on the add-on. A request that gets no answer is `unreachable`, status 429 is `rateLimited`, status 403 is `refused`, and a download that breaks off is `downloadFailed`. Each request that gets no answer, or a status of 400 or more, adds one `github_request_failed` line to `webview.log` with `net=dns|connect|tls|timeout|proxy|other` or `status=<number>`, and `via=proxy` when a proxy is set.

### Looking for updates

On a thread of its own, Banana looks at the newest release of each installed official add-on, also one that is off. While **Check for updates automatically** is on, it does so at each start, then every 20 to 28 hours while it stays open, and when Settings asks for the add-on list (the Accounts and Audio quality pages) if the last check is at least an hour old. A check that got no answer is tried again after 60 to 80 minutes. With the switch off none of these happen, and only the button asks; turning it on again makes a check that is due. The times are on the monotonic clock, so a changed PC clock does nothing and a long sleep makes one check, not several. It reads the signed file list and the manifest file the list names, checks both against the list, and goes no further: it downloads no program, installs nothing and starts nothing. When the release is newer than the installed version, at or above the add-on's lowest allowed version, and its manifest is one this Banana can read, the add-on's entry in `addons` carries `update: true`, and the row shows **Update**. A release that is the same version, older, below the floor, or needs a newer Banana is not offered, even when the files on disk differ from the same version; **Reinstall** puts the release's files back. It is in the More menu of an official add-on that is off, changed or stopped, and is the main button of one that cannot be loaded. Being offline, rate limited or any other failure of these checks is silent. Only an installed official add-on is looked up, so with none installed Banana still makes no add-on request.

While an official add-on is installed, Settings > Accounts has a **Check for add-on updates** button. The host offers it with `can_check_updates: true` on the `addons` message, sends `checking_updates: true` while the check it asked for runs, and answers the `checkAddonUpdates` operation. This check reports its result on the add-on (**Update available**, `upToDate`, or a problem code). No check installs anything.

## Uninstalling

**Uninstall** stops the add-on, drops it from `addons.json`, deletes its folder and removes its AppContainer profile with the data in it, such as a sign-in. It works for every installed add-on, including one copied by hand. The add-on gets up to one second to end on its own and is then ended by force; the folder and the sandbox go once its process is gone. Playback and the rest of Banana do not wait for that, and an update waits the same way before it replaces the folder. A sandbox that cannot be removed, because a file in it is still open, stays listed in `addons.json` and is tried again whenever Banana reads the add-on folders. Until it is gone, Banana does not install that add-on again, so a new install never gets the old data; the row shows `oldDataNotRemoved`. If the folder cannot be moved, the add-on stays listed and turned off, and the row shows `notRemoved`. For the official SoundCloud add-on, Banana first deletes the session it kept in Credential Manager. If that fails, the uninstall stops there and the row shows `sessionNotRemoved` (see [the SoundCloud sign-in window](#the-soundcloud-sign-in-window)).

Deleting the folder by hand does the same the next time Banana reads the add-on folders (at start, when Settings opens or when a switch changes). This also happens for an add-on that was turned off before its folder was deleted. A folder that still exists but was not read (past the limit of 16) keeps its entry.

## The manifest

`addon.json` is UTF-8 JSON, at most 16 KiB. Unknown fields make it invalid.

```json
{
  "schema": 1,
  "id": "soundcloud-web",
  "name": "SoundCloud (unofficial)",
  "version": "0.1.0",
  "kind": "provider",
  "description": "Searches SoundCloud without an account.",
  "disclaimer": "Using this code to connect to SoundCloud's API is probably forbidden by them. Use at your own risk.",
  "homepage": "https://github.com/example/banana-soundcloud-addon",
  "provider": {
    "source": "soundcloud",
    "executable": "bin/banana-soundcloud.exe",
    "capabilities": ["search"]
  }
}
```

| Field | Rule |
|---|---|
| `schema` | `1`. A higher number shows the add-on as needing a newer Banana. |
| `id` | Lowercase letters, digits and `-`, starting with a letter or digit, at most 40 characters. Equal to the folder name. |
| `name` | 1 to 60 characters, plain text, not blank once control characters are removed. The same goes for `description` and `disclaimer`. |
| `version` | 1 to 20 characters of letters, digits, `.`, `+` and `-`. |
| `kind` | `"provider"`. `"theme"` is reserved for later. |
| `description` | Optional, at most 300 characters. |
| `disclaimer` | Required, 1 to 600 characters and at most 1800 bytes as UTF-8, which is 600 characters in every script in everyday use. Banana never cuts it; a longer one makes the manifest invalid. Settings always shows it on the add-on's row. |
| `homepage` | Optional `https://` link, at most 200 characters. |
| `provider.source` | The source it serves, such as `soundcloud` or `spotify`: a lowercase letter, then 1 to 23 lowercase letters or digits. |
| `provider.executable` | A path inside the add-on folder ending in `.exe`, at most 200 characters, with no `..`, drive or stream name. After links are followed it must still be a file inside the folder, at most 64 MiB. |
| `provider.capabilities` | One or more of `search`, `resolve`, `browse`, `browseTracks`, `play`, `account`, `library`, `catalogSearch`, `related` and `listen`. `listen` needs `account` (see [Listening](#listening-listen)). `related` names songs similar to one track (see `providerRelated` below); a Banana that does not know the word refuses the manifest, and its update check never offers such an add-on. `library` needs `account`: Banana then shows the signed-in account's own lists (see [The account's library](#the-accounts-library-library)). `catalogSearch` needs `search`: Banana then also asks for the artists and albums of a search (see below). `browseTracks` needs `browse` and lists artist, album or playlist tracks in pages. Banana uses all but `resolve` today. |

Banana cleans every text field before the page sees it, and the page draws it as plain text.

## Turning an add-on on

A newly found add-on that was copied in by hand is off, and nothing from it runs. An official add-on is turned on by the user's own Install click instead (see What an install turns on). When the user turns it on in Settings, Banana checks the manifest, hashes the executable (SHA-256), saves the hash in `addons.json` and starts that file. Before every later start Banana hashes the file again. If it changed, the add-on stays off with the state `changed` until the user turns it on again, which pins the new hash.

Turning an add-on off removes its entry and stops its process.

## The sandbox

Every add-on process runs:

1. **In its own AppContainer**, named `Banana.Addon.<id>`, with only the `internetClient` capability. It cannot read the user's files, Banana's data or other add-ons. Banana lets it read and run its own add-on folder.
2. **With one writable folder**, its AppContainer folder under `%LOCALAPPDATA%\Packages`. Its path is in `BANANA_ADDON_DATA`. Keep any state there, such as a sign-in.
3. **In a kill-on-close job**, so it ends when Banana ends.
4. **With a clean environment**: `SystemRoot`, `LOCALAPPDATA`, `TEMP` and `TMP` (all inside its own folder), `BANANA_ADDON_DATA`, `BANANA_ADDON_PROTOCOL=1` and `BANANA_ADDON_FEATURES` (see [Optional fields](#optional-fields)). When Banana itself goes through a proxy, `HTTPS_PROXY` names it. A proxy on the user's PC is left out, because the AppContainer can't reach it, and so is one whose address holds a name or password. The bypass list is not passed on: it can name a company's internal hosts, and an add-on only reaches its service on the internet. The add-on reads them when it starts; a proxy switched on or off later counts from its next start. Nothing else from Banana or the user is passed on.

Nothing from an add-on runs in the page. The page only gets tracks and states that Banana built and checked.

## Lifecycle

- Banana starts each add-on that is on after the main window's page has loaded, one at a time.
- Banana sends `hello`. The add-on must answer `hello` within 5 seconds, with `protocol: 1` and capabilities that its manifest also lists. The 5 seconds are counted from when the process has been started. An add-on that does not answer in time is stopped, Settings says it did not start, and Banana tries it again as below.
- A test build with its own data folder adds `.Test` to the sandbox name and to the name of the saved SoundCloud sign-in in Credential Manager, so it cannot reach the real Banana's.
- If the process ends or breaks the protocol (a bad or oversized frame, an unknown message, an answer to a request Banana never sent, a second answer to one request, an answer of the wrong kind), Banana stops it. When the process of a running add-on ends on its own, or an add-on does not answer `hello` in time, Banana starts it again after 2 seconds, and once more after 15 seconds if it ends again. After that it stays off and Settings offers **Restart**; an add-on that then ran for 10 minutes gets both tries back. A protocol break is not restarted: the user clicks **Restart**.
- Banana reads standard error and throws it away.
- When Banana quits it sends `shutdown`, waits up to one second, then ends the process.

Two add-ons for the same source: the one already running keeps it, and the other shows that another add-on serves that source. At startup the one whose folder name sorts first wins. When the running one stops or is turned off, the waiting one starts.

## Protocol

Frames go over standard input and output: a 4-byte little-endian length, then that many bytes of UTF-8 JSON. Frames from the add-on are at most 1 MiB, frames from Banana at most 64 KiB. Every message is one object with a `type`. Unknown fields are refused both ways.

Banana to the add-on:

| `type` | Fields | Answer |
|---|---|---|
| `hello` | `protocol: 1`, `banana` (Banana's version); `signInWindow: true` only when Banana offers its sign-in window to this add-on (see below), otherwise left out | `hello` |
| `search` | `id`, `query` (1 to 120 bytes) | `results` or `error` |
| `catalogSearch` | `id`, `query` (1 to 120 bytes); only to an add-on that lists `catalogSearch` | `catalog` or `error` |
| `artist` | `id`, `ref` (at most 500 bytes); only to an add-on that lists `browse` | `artist` or `error` |
| `collection` | `id`, `ref` (at most 500 bytes); only to an add-on that lists `browse` | `collection` or `error` |
| `account` | `id`, `action`: `status`, `signIn` or `signOut` | `account` or `error` |
| `accountToken` | `id`, `token` (1 to 4096 printable ASCII bytes): a web session from Banana's sign-in window. Only for `soundcloud-web`, and only after it asked for the window | `account` or `error` |
| `artistTracks` | `id`, `ref` (the artist's link, or the link of an album or playlist, which lists that release's songs in its own order), optional `cursor` (left out for the first page, otherwise the `next` of the page before). Sent only to an add-on whose `hello` listed `browseTracks`. | `artistTracks` or `error` |
| `related` | `id`, `ref` (one track's link). Sent only to an add-on whose `hello` listed `related`. An add-on leaves out songs that cannot play in full, and the track itself. | `results` or `error` |
| `library` | `id`, `list` (`likes`, `playlists`, `likedPlaylists` or `following`), optional `cursor` as in `artistTracks`. Sent only to an add-on whose `hello` listed `library`, and only while its account is signed in. | `library` or `error` |
| `play` | `id`, `track` (the add-on's track id), `positionMs` | `playback` events, or `error` |
| `pause`, `resume`, `stop` | `id` | `playback` events |
| `seek` | `id`, `positionMs` | `playback` events |
| `volume` | `id`, `percent` (0 to 100) | none |
| `listenStart` | `id`, `title`, `artist`, optional `album` and `durationMs`, `positionMs`, `startedAt` (seconds since 1970), `nowPlaying` | none |
| `listenPause`, `listenResume`, `listenEnd` | `id`, `positionMs` | none |
| `listenSeek` | `id`, `fromMs`, `positionMs` | none |
| `shutdown` | none | none; exit |

The `resolve` request is reserved for later add-ons.

The add-on to Banana:

| `type` | Fields |
|---|---|
| `hello` | `protocol: 1`, `capabilities: [...]`, optional `name` (at most 60 characters) |
| `results` | `id`, `tracks` (at most 50) |
| `artistTracks` | `id`, `tracks` (at most 50; an artist's newest first, a release's in the release's own order), optional `next` (1 to 400 printable characters with no quotes or angle brackets: the `cursor` that asks for the page after this one; left out after the last page). A page may hold no tracks and still have a `next`. Optional `incomplete: true` says the list goes on past what the add-on could reach (a missing `next` is then not the end). |
| `library` | `id` and the list asked for: `tracks` for `likes`, `artists` for `following`, `collections` for the two playlist lists (at most 50; the other two are left out). Optional `next` and `incomplete`, as in `artistTracks`. |
| `catalog` | `id`, `artists` and `collections` (at most 10 each, see below) |
| `artist` | `id`, `artist`, `tracks` (at most 50), `collections` (at most 50, see below) |
| `collection` | `id`, `collection`, `tracks` (at most 50) |
| `account` | `id`, `signedIn`; optional `display` (the account's name), `needs: "premium"`, `authUrl` and `userCode`, or `signInWindow: true` |
| `signedOut` | none. Only with `listen`: the service no longer takes the sign-in, so the row says to connect again |
| `playback` | `id`, `state`: `playing`, `paused`, `ended` or `failed`; `positionMs`; optional `durationMs`; optional `reason` with `failed`, only when `playbackReason` is in `BANANA_ADDON_FEATURES` |
| `error` | `id`, `code`: `offline`, `rateLimited`, `notFound`, `unsupported`, `failed`, or `signedOut` (nobody is signed in, or the service no longer takes the sign-in; a short hiccup is `offline`); optional `retryAfterMs` |

#### Optional fields

Some fields came after the first add-ons were released. `BANANA_ADDON_FEATURES` holds one word for each kind this Banana reads, with spaces between them. An add-on sends such a field only when its word is there, because a Banana that does not know a field stops the add-on. Without the variable, send none of them. The words are not in `hello`: released add-ons refuse a `hello` with a field they do not know, but they ignore a variable.

| Word | Fields |
|---|---|
| `artists` | `artists` on a track, on each entry of `collections` and on `collection`: at most 20 of `{ "id", "name" }`, one for each credited artist. `id` is the `ref` of that artist's page. |
| `releaseDate` | `releaseDate` on each entry of `collections` and on `collection`: `YYYY-MM-DD`, `YYYY-MM` or `YYYY`. |
| `trackDates` | `releaseDate` and `uploadDate` on a track, in the same form (see [The day of a track](#the-day-of-a-track)). |
| `appearsOn` | `appearsOn: true` on an entry of `collections` in an `artist` answer: a release of someone else that this artist is on. |
| `playbackReason` | `reason` on a `playback` event with `state: "failed"`. `keyRefused`: the service refused the song's key, so it refuses this account and not just this song. Banana reads a reason it doesn't know as no reason. |
| `outputReason` | With `playbackReason`, two more reasons a play can't start. `outputBusy`: Windows refused the sound output because another program holds it for itself (`AUDCLNT_E_DEVICE_IN_USE`). `noOutput`: there is no sound output. Banana names them as it does for its own player, and they never count as a refused key. |
| `isrc` | `isrc` on a track: the recording's ISRC as the service gives it, twelve upper-case letters and digits without hyphens. Only Listen together reads it, to find the same recording on another service. A code in another form is ignored and the track stays. |
| `artistBanner` | `bannerUrl` on the `artist` of an `artist` answer: the wide picture at the top of the artist's own page on the service. It follows the picture hosts of `artworkUrl`. For SoundCloud it is the profile's `visuals` picture (`https://i<n>.sndcdn.com/visuals-...`), for Spotify the page's header picture as `https://i.scdn.co/image/<id>`. An address that breaks this is left out and the artist stays. |

`artist` stays the full credit as one text and is always required. A credit whose `id` or `name` fails its check, or a day that does not exist, is left out and the rest stays. SoundCloud credits are ignored, since the uploader's page follows from the permalink.

#### The day of a track

A track can say when it came out (`releaseDate`) and when it was put on the service (`uploadDate`), in every answer that holds tracks: `results`, `artist`, `collection` and `artistTracks`. Send them only when `trackDates` is in `BANANA_ADDON_FEATURES`.

```json
{"id": "soundcloud:tracks:1", "title": "Song", "artist": "Uploader",
 "permalink": "https://soundcloud.com/uploader/song", "releaseDate": "2003-06-02"}
```

- Banana uses `releaseDate` when there is one and `uploadDate` otherwise. An old song can be uploaded today, so never send the day of an upload as `releaseDate`.
- When the service names no day, leave both out. Don't guess one from the title or the album.
- A day outside 1900 to 2100, one that is not on the calendar, or a value with a time in it counts as missing. The track stays.
- For SoundCloud, `releaseDate` is the track's `release_date`. Only when that is empty, `uploadDate` is its `display_date`, or `created_at` without one. `display_date` can be either kind of day, so it is never a `releaseDate`. Send the first ten characters, which are the day in UTC.

The day fills the Year filter in search and the day column of a SoundCloud song list, headed Released, Uploaded, or Date when the list has both kinds.

#### Artist and album pages (`browse`)

An add-on with `browse` answers two requests: `artist`, with the artist, their top songs and their releases, and `collection`, with one album, EP, single or playlist and its songs.

```json
{"type": "artist", "id": 9, "ref": "spotify:artist:0OdUWJ0sBjDrqHygGUXeCF"}
```

```json
{"type": "artist", "id": 9,
 "artist": {"id": "spotify:artist:0OdUWJ0sBjDrqHygGUXeCF", "name": "Band",
            "permalink": "https://open.spotify.com/artist/0OdUWJ0sBjDrqHygGUXeCF"},
 "tracks": [],
 "collections": [
   {"id": "spotify:album:4aawyAB9vmqN3uQ7FjRGTy", "title": "First", "kind": "album", "artist": "Band",
    "permalink": "https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy", "releaseYear": "2024", "trackCount": 9}
 ]}
```

The fields of `artist` and of a `collections` entry are those of `catalogSearch` below, and `collection` may also have `artistPermalink` and `description`. Each source has its own rules for `ref`, `id` and `permalink`. An item that breaks one is left out, and a page whose own artist or album breaks one counts as failed.

| Source | `ref` | `id` and `permalink` |
|---|---|---|
| `soundcloud` | the page's permalink | A profile `https://soundcloud.com/<user>` or a set `https://soundcloud.com/<user>/sets/<slug>`. |
| `spotify` | `spotify:artist:<id>`, `spotify:album:<id>` or `spotify:playlist:<id>`; anything else is answered `notFound` without asking the add-on. `artistTracks` takes any of the three | `<id>` is exactly 22 letters and digits, and the permalink is `https://open.spotify.com/artist/<id>`, `/album/<id>` or `/playlist/<id>` with the same id. A playlist has `kind: "playlist"`, and an album never has. `artistPermalink` is the page of the first of `artists`. |
| others | 1 to 500 printable ASCII characters without `<`, `>` or quotes | Any plain `https://` address. |

An `artist` answer holds at most 50 releases of the artist's own, and 20 more with `appearsOn: true`. Put those last, because Banana leaves out releases from the end when a page is too long for one message. They get a shelf of their own, which names whose release each one is. Leave them out when `appearsOn` is not in `BANANA_ADDON_FEATURES`. Banana stops an add-on that sends the field in any other answer.

Answer `error` with `offline`, `rateLimited` or `notFound` when that is the reason, because the page tells the user. When the reason is that nobody is signed in, answer `failed`: Banana already knows it from the `account` answers and says so.

#### Artists and albums of a search (`catalogSearch`)

An add-on whose manifest and `hello` list `catalogSearch` (next to `search`) is asked for the artists and for the albums and playlists of a query in a request of its own. Banana sends it right after the `search` for the tracks, with another `id`:

```json
{"type": "search", "id": 7, "query": "inoqx"}
{"type": "catalogSearch", "id": 8, "query": "inoqx"}
```

```json
{"type": "catalog", "id": 8,
 "artists": [
   {"id": "soundcloud:users:12345", "name": "inoqx", "permalink": "https://soundcloud.com/inoqx",
    "avatarUrl": "https://i1.sndcdn.com/avatars-abc-large.jpg", "followersCount": 1200, "trackCount": 40,
    "verified": false}
 ],
 "collections": [
   {"id": "soundcloud:playlists:678", "title": "INOQX LOST FILES 1", "kind": "album", "artist": "inoqx",
    "permalink": "https://soundcloud.com/inoqx/sets/lost-files-1", "artworkUrl": "https://i1.sndcdn.com/artworks-xyz-large.jpg",
    "releaseYear": "2025", "trackCount": 8}
 ]}
```

- **The tracks never wait for it.** The add-on must work on both requests at the same time and send each answer as soon as it is ready, in either order. It must not hold back `results` to add anything, and `results` carries tracks only.
- Banana keeps at most one `catalogSearch` out per add-on, in a place of its own next to the 4 other requests. A newer one waits for the answer and replaces an older one that is still waiting. A slow `catalogSearch` never holds up a `search`.
- Both lists are always present, may be empty, and are at most 10 long, in the add-on's own order of relevance. When only part of it could be found, the add-on sends that part. It answers `error` when nothing could be asked. Banana then keeps the tracks and offers to try the artists and albums again.
- Each artist has the fields of the `artist` answer's `artist`, and each collection those of its `collections` entries, with the same checks: `id`, `name` or `title`, `kind` (`album`, `ep`, `single` or `playlist`), `artist` and `permalink` are required, the rest optional, and an unknown field breaks the protocol. A SoundCloud `permalink` must be a profile (`https://soundcloud.com/<user>`) or a set (`https://soundcloud.com/<user>/sets/<slug>`); an item that fails a check is left out. Banana does not show `description` or `location` in search.
- An add-on that does not list `catalogSearch` is never sent one and works as before. A Banana that does not know `catalogSearch` refuses the manifest (Settings says it needs a newer Banana), and its update check never offers such a release.
- Pictures follow the track covers' rules: only the picture hosts of the source, fetched by Banana, never by the page.

`id` is a number Banana picks, and each request gets exactly one answer. Banana keeps at most 4 requests out at once per add-on, not counting one `catalogSearch` and one lookup: a `resolve` (for Listen together or for a song Recently played kept), or a `search` Listen together makes for a song the other side plays from another service, whose answer never reaches the page, and at most one of them a search. After any `rateLimited` answer, Banana sends that add-on no artist page that Home asks for by itself, no cover read (a `collection` asked only for its picture) and no `resolve` for 5 minutes, and answers them as rate limited itself. Searches, pages the listener opens and Home's Try again still go. A newer search waits until the one out is answered or times out, and replaces an older one that is still waiting, which is answered as failed. An add-on may work through its searches in turn, so this way a search the user already typed past never holds up the newest one for longer than the search that is already out. A `catalogSearch` is the exception: it runs next to the search, and a `search` must be answered even while a `catalogSearch` is stalled. A request without an answer after 15 seconds fails. One late answer to it is ignored; Banana remembers the last 64 requests that timed out, and an answer to an older one counts as an id it never sent.

### Accounts and signing in

Banana asks an add-on with the `account` capability for `status` after its `hello`. Settings then shows whether the user is signed in on the service's row, with a Connect or Disconnect button. With no `account` capability the row only says Installed, and no Connect button shows.

A sign-in starts the service's own browser or device step, so the add-on never sees the user's password in Banana:

1. The user clicks Connect and Banana sends `signIn`.
2. The add-on answers at once, without waiting for the user, with `signedIn: false` and `authUrl`, plus `userCode` if the service shows one.
3. Settings shows where to finish. For a sign-in that gives neither an address nor a code, the row says "Finish in the SoundCloud window." (or the service's name; an account with `window: true`, which waits in a window of Banana's own, reads the same) and shows no address or code; it offers only Cancel. Otherwise the row says "Finish in your browser." and shows the address and the code, with Open link. For the signed release of the official Spotify add-on (`spotify-librespot`, `Addons::is_verified`), Banana also opens the waiting address in the system browser on its own when the sign-in starts, if it is an HTTPS Spotify address. Other add-ons, and a `spotify-librespot` folder copied in by hand or changed after the install, open the browser only when the user clicks Open link. The Last.fm row of Settings > Integrations has no Connect button: after the switch is pressed it opens the waiting address once on its own, with `openAddonSignIn { id, auto: true }`. Banana opens it only for the signed release of the official Last.fm add-on (`lastfm`, `Addons::is_verified`), and only when the address is `https://www.last.fm/api/auth` by host and path. A copied or changed `lastfm` folder, and any other address, wait for Open link. Banana 0.1.0 opened Spotify's address in a WebView2 window of its own instead, where Spotify's login could fail with "Something went wrong."; 0.1.1 dropped that window. At start Banana still deletes a leftover profile folder of that window, `%LOCALAPPDATA%\Banana\WebView2\spotify-signin`.
4. Banana asks `status` every 3 seconds. While the sign-in still waits, the add-on answers with `authUrl` again. When it worked, `signedIn: true`. An answer with neither means it failed.
5. After 10 minutes, or when the user clicks Cancel, Banana sends `signOut`, which must also drop a waiting sign-in.

`authUrl` must be `https://`, at most 500 characters of plain URL characters, with a normal host name and no user name in it. `userCode` is 1 to 32 letters, digits, spaces or hyphens, and comes only with `authUrl`. A signed-in answer has neither. Anything else is a malformed frame.

#### The SoundCloud sign-in window

SoundCloud has no device-code sign-in, so the official SoundCloud add-on (`soundcloud-web`) can ask Banana to open SoundCloud's own sign-in page in a window of Banana's. Banana's `hello` says it can with `signInWindow: true`, and the add-on offers the window only when that field is there. Banana sends the field only to `soundcloud-web` at version 0.2.0 or later (`SIGN_IN_WINDOW_MIN_ADDON`), because earlier releases refuse a `hello` with a field they do not know, and only when that add-on is the signed release Banana installed (`Addons::is_verified`, above). A `soundcloud-web` folder copied in by hand, or one whose files changed after the install, gets no field: no window, no kept session offered at start, and a session from the window is never handed to it. Reinstall gives an existing install the record. Every other add-on, and an earlier SoundCloud release, gets the same `hello` as before, and a Banana without the window never sends the field, so the add-on keeps its old behavior there. Banana opens the window only for an add-on it sent the field to. Any other add-on that asks gets the answer of a sign-in that ended without an account.

1. The user clicks Sign in and Banana sends `signIn`. The add-on answers `signedIn: false, signInWindow: true`, with no `authUrl` or `userCode`.
2. Banana opens the sign-in window. Settings shows the sign-in as waiting, with `account.window: true` and no link or code. `openAddonSignIn` brings the window to the front, and does nothing when it has just closed. Banana does not ask the add-on anything while the window is open.
3. The window has its own WebView2 profile (`%LOCALAPPDATA%\Banana\WebView2\soundcloud-signin`), with no Banana bridge or IPC. Top-level navigation stays on HTTPS `soundcloud.com` hosts, downloads are refused, and devtools and the context menu are off. It has Banana's app icon, opens at 1000x860 (shrunk to fit the screen's work area), and its WebView2 environment starts with `--hide-scrollbars`, because SoundCloud's page always shows a vertical scrollbar otherwise; the wheel and keyboard still scroll. Unlike Banana's other web views, this environment keeps Microsoft Defender SmartScreen on, for the popup too. A social button's popup opens in a second web view on the same profile, in a small window Banana owns. That popup may visit any HTTPS host, shows the host of its current page in the title (the end of a long one), cannot download or open more popups, and goes away when it calls `window.close()` or the user closes it. Email sign-in needs no popup.
4. When SoundCloud sets a new `oauth_token` cookie in that profile, Banana closes the window, deletes the profile folder and sends the value to the add-on in `accountToken` over its standard input. The add-on checks it and answers with `account`: `signedIn: true` with `display`, or `signedIn: false` when the session does not work (the sign-in failed).
5. Only after `signedIn: true` does Banana keep the session, in Windows Credential Manager under `Banana.Addon.soundcloud-web.Session`. At the next start, when the add-on answers its first `status` with `signedIn: false, signInWindow: true`, Banana offers the kept session once in `accountToken`. If the add-on refuses it, Banana deletes it and the account is signed out. If the check gets no answer, or the add-on answers it `offline`, the session is kept and Banana asks for the status again after 30 seconds, then after 1, 2 and 5 minutes, offering the session each time. A click on Connect or on Forget saved sign-in ends those tries.

When an `accountToken` has no answer after 15 seconds, the sign-in or the restore has failed, and Banana sends `signOut` so the add-on drops a session it may still be checking.

Closing the window by hand cancels the sign-in with no problem shown. A window that cannot open ends it with `signInFailed`. Cancel in Settings, the 10-minute limit, or the add-on stopping close the window and clear its profile. Banana also deletes a profile folder left by a crash or a failed cleanup each time it starts, before any window opens. Sign out and uninstalling the add-on delete the kept session and the profile folder, and the session goes first. If it cannot be deleted, nothing else happens. Sign out leaves the account signed in with `signOutFailed`, and the add-on is not told to sign out. Uninstall leaves the add-on installed and running, with the row problem `sessionNotRemoved`. Either way, no session is left in Credential Manager for a later start to bring back while Settings says signed out. Uninstalling while the window is open first cancels the sign-in and closes the window. The uninstall then goes on as above once the window is gone, so a profile folder that cannot be deleted stops it with `sessionNotRemoved` too. The token never reaches the page or the log, and its `Debug` output is redacted.

### The account's library (`library`)

An add-on whose manifest and `hello` list `library` (next to `account`) is asked for four lists of the signed-in account: its liked songs, its own playlists and albums, the ones it liked, and the artists it follows.

```json
{"type": "library", "id": 12, "list": "playlists"}
```

```json
{"type": "library", "id": 12,
 "collections": [
   {"id": "soundcloud:playlists:678", "title": "Late drives", "kind": "playlist", "artist": "Nate",
    "permalink": "https://soundcloud.com/nate/sets/late-drives", "trackCount": 24}
 ],
 "next": "playlists~42~offset=30&limit=30"}
```

- It is read only. Banana has no request that likes, follows or edits anything on the service.
- Entries have the fields and checks of `results`, `artist` and `collections`, in the service's own order. An entry that fails a check is left out, and an unknown field breaks the protocol. Banana ignores `description` and `location` of an artist here.
- Paging is that of `artistTracks`: `next` is the `cursor` of the page after, left out after the last page. `incomplete: true` says the list goes on past what the add-on could reach. Keep a page to about 30 entries, because Banana cuts one that does not fit its own 64 KiB page message and cannot go on after the cut.
- An add-on ties its cursors to the account, and answers `signedOut` when nobody is signed in or the service no longer takes the sign-in. A `signedOut` signs nobody out by itself. When the account shows signed in, Banana asks the add-on `account` with `status`, at most once in 10 seconds, and that answer decides. An add-on should know it without asking its service. The SoundCloud add-on is not asked: it keeps a refused session until the user disconnects.
- Banana sends `library` only while `account` says signed in and no `signOut` is on its way. An answer that arrives after a sign-out or another sign-in is dropped, and the page is told `signedOut`. The same goes for a `collection` or `artistTracks` answer that was asked for while the account was signed in, because it may be a private playlist.
- At most 4 of these requests are out at once, in places of their own next to the 4 others, and the page sends one at a time. The add-on should work on them apart from pages and account requests.
- An add-on that does not list `library` is never sent one. It must also leave the word out of its `hello` when it has no `account` to list, as the SoundCloud add-on does when Banana offers no sign-in window. A Banana that does not know `library` refuses the manifest, as with `catalogSearch`.
- For SoundCloud, private songs are left out, because the official player cannot play them. The account's own private playlists are listed, and the add-on answers `collection` and `artistTracks` for those with the session.

No session travels in these messages. The add-on already holds the one it accepted in `accountToken`, which only the verified release is ever given.

### Playing

An add-on with `play` plays its own tracks through the computer's audio. Banana tells it what to do and shows what it reports.

- `play` starts a track. Its `id` names this play, and every later message about it carries the same `id`. Banana sends `volume` just before it, and again whenever the volume changes.
- Send `playback` when the state changes, and every second or so while the track plays so the position moves. `durationMs` once is enough. `ended` means the track ran out; `failed`, or an `error` with the play's `id`, means it could not be played.
- While a track should be playing, 20 seconds without a `playing` event counts as failed. A paused or ended play may stay silent.
- Events and errors for an earlier play are ignored, so an add-on need not race a `stop`.
- More than 100 `playback` events in a second stops the add-on.

Only one add-on track plays at a time. The queue shows one that cannot play as unavailable, with Skip and Retry. Add-on tracks are not saved with the queue, liked or added to playlists, and Banana's equalizer, loudness and crossfade do not apply to them.

### Listening (`listen`)

An add-on with `listen` is told what plays from Apple Music and from the Spotify add-on, so that it can keep a listening history such as Last.fm's. It is told nothing about any other song: songs from the PC, songs the listener uploaded to their Apple library, SoundCloud and the demo are not sent, not even as skipped. No path, account or sign-in is sent.

Only a signed release that Banana installed (`Addons::is_verified`) is told, and only while its account is signed in. A folder copied in by hand is told nothing. Test builds (`cdp-test`) also tell a copied folder under an official id, to try an add-on before it has a release.

`listenStart` comes when the song is really heard, not when Play is pressed. Its `id` names this play, and the other messages carry it. A song that plays again with Repeat one is a new play. `listenPause` also comes when the position has not moved for 10 seconds. `listenSeek` says the part between `fromMs` and `positionMs` was not heard. An add-on that signs in halfway through a song hears of the next one. What counts as a listen is up to the add-on. Banana never waits for it.

### Tracks

A track:

```json
{ "id": "soundcloud:tracks:123", "title": "Night Drive", "artist": "Uploader", "album": "Optional",
  "durationMs": 215000, "permalink": "https://soundcloud.com/uploader/night-drive" }
```

- `id`: 1 to 200 bytes of letters, digits and `:._/-`. The add-on's own id for the track. For `spotify` it is `spotify:track:` and exactly 22 letters and digits.
- `title` and `artist`: required, 1 to 512 bytes. A track without an artist is dropped, so credit is never blank.
- `album`: optional, at most 512 bytes. A blank or longer album is left out and the track stays. `durationMs`: optional, at most 24 hours.
- `permalink`: required for `soundcloud`. It must be a public SoundCloud track link, not a playlist.
- `artworkUrl`: optional, the cover. For `soundcloud` it must be an `https://` address on SoundCloud's picture hosts (`i1.sndcdn.com` and the same with another number), without a query. Banana downloads the 300 px form of it. For `spotify` it must be `https://i.scdn.co/image/` and 40 lowercase hex digits, and Banana downloads it as it is, so name the size close to 300 px. Banana fetches the picture itself, at most 256 KiB (512 KiB for the picture at the top of a page), keeps it in memory only and shows it from its own `/art/` route. Any other address is ignored and the result shows the source's logo instead.

A SoundCloud track becomes the same song as a pasted SoundCloud link. It plays through SoundCloud's official widget with the uploader's credit and SoundCloud's mark, exactly like a pasted link. The page can queue a whole artist or release at once from the tracks the add-on listed, with no lookup for each. A track of any other source is kept only when its add-on has `play`: it is named by the source and `id`, and only that add-on plays it. The page can queue it only from a search result, artist page or album page Banana still holds, so the text shown is always what the add-on sent.

## Page messages

- `addons { addons: [...] }` goes to the page when Settings opens and whenever a state changes. At start it is sent only when an add-on is installed. Each entry has `id`, `name`, `version`, `kind`, `source`, `capabilities` (the manifest's list, or while the add-on runs what it said in its `hello`, which can be less), `description`, `disclaimer`, `homepage`, `official` (the id is in Banana's list), `enabled` (the user turned it on; this can be true while the state is `invalid` or `changed`, so the page can still offer to turn it off), `state` (`off`, `starting`, `on`, `failed`, `changed`, `invalid`, `available` or `installing`) and an optional `problem` code (`manifest`, `executable`, `tooMany`, `newerSchema`, `tooOld`, `didNotStart`, `stopped`, `sourceTaken`, `notPublished`, `unreachable`, `rateLimited`, `refused`, `downloadFailed`, `badSignature`, `badPackage`, `sessionNotRemoved`, `notRemoved` or `oldDataNotRemoved`). An entry can also have a `notice`, which is not a fault: `upToDate` after an install or a check by button that found nothing newer. The next add-on request clears it. `unverified: true` means the id is official but the files are not a signed release Banana installed, in any installed state; the page shows Not from Banana and offers Reinstall. `update: true` means the last check found a newer release this Banana can run, and is left out otherwise. The message itself carries `can_check_updates: true` while an official add-on is installed and `checking_updates: true` while a check by button runs; both are left out otherwise. A running add-on with an account also has `account`: `state` (`checking`, `signedOut`, `signingIn` or `signedIn`) and optionally `display`, `needs`, `url`, `code`, `window` (true while the sign-in waits in Banana's SoundCloud sign-in window) and `problem` (`signInFailed`, `signOutFailed` or `sessionRestoreFailed`).
- An official add-on that is not installed is listed too, with state `available`, or `installing` while it is fetched. Its `version` is empty, its `capabilities` list is empty and it has no `description` or `homepage`.
- `setAddonEnabled { id, enabled }` from the page turns one on or off. It is ignored while that add-on is being installed.
- `installAddon { id }` installs or updates an official add-on, and turns it on as described under "What an install turns on". Any other id is refused. For an installed add-on that is already current, the fresh list carries `notice: "upToDate"` on it.
- `checkAddonUpdates {}` asks for a check for newer releases now.
- `uninstallAddon { id }` removes an installed add-on.
- `addonAccount { id, action }` with `signIn` or `signOut`. `signOut` also cancels a waiting sign-in.
- `openAddonSignIn { id, auto? }` opens that add-on's waiting sign-in address in the default browser, at most once a second. With `auto: true`, sent without a click, it opens only Last.fm's own sign-in page for the signed Last.fm add-on and otherwise does nothing (see Sign-in above). The page names only the add-on, never the address. For a sign-in in Banana's SoundCloud window (`account.window`), it brings that window to the front instead.
- `providerSearch { source, query }` from the page searches a source an add-on serves. The answer is `providerSearchResults { source, query_id, tracks, credits, dates, failed, problem? }`, where `query_id` is the request's envelope id. `credits` has one list for each track, in the same order, of `{ id, name }` for its credited artists. It is left out when no track has any. `dates` has one entry for each track the same way: `null`, or `{ day, uploaded }`, with `uploaded: true` only when the day is that of the upload. With no add-on serving that source, `failed` is true at once. `problem` is as in `providerArtist` and left out when it is not known. After `signedOut` the page gets `addons` in any case, also when the account turns out to be signed in.
- `providerSearchCatalog { source, query }` asks an add-on with `catalogSearch` for the artists, albums and playlists of the same query, separately from the songs and only once typing has paused for 400 ms. The answer has the same name: `providerSearchCatalog { source, query_id, artists, collections, failed }`, with an envelope id of its own. An artist has `id`, `name`, `permalink` and optional `followersCount`, `trackCount`, `playlistCount` and `verified`. A collection has `id`, `title`, `kind`, `artist`, `permalink` and optional `releaseYear` and `trackCount`.
- Search shows the tracks as soon as they are there, and SoundCloud's artists and albums as cards when they land. They are scored by the same rules as every other card and can become the top result. The page keeps still for them: the cards follow the ones from other sources in each section, a section that only they fill goes last, and no song row moves. An artist named exactly like an Apple Music or local artist in the results joins that card.
- `providerSearchArt { source, query_id, covers }` follows with the covers of either answer as they arrive. Each cover has `index`, the result's place in `tracks`, and `art_url`, a local `/art/` path. A cover from `providerSearchCatalog` also has `of: "artist"` or `of: "collection"`, and `index` is then its place in that list. A newer request of the same kind stops the downloads of the one before.
- `providerLookup { source, ref }` asks for one song by its reference, such as `spotify:track:…`, through an add-on with `resolve`. The page sends it only when the listener presses a Spotify song that Recently played kept from an earlier run and no add-on has named since Banana started, never at start or while Home loads. It is sent as `resolve` and shares the one lookup with Listen together. The answer has the same name: `providerLookup { source, query_id, track, problem }`. `track` is the add-on's song, which may then play, or null with `problem` `off`, `signedOut`, `notFound`, `rateLimited`, `offline` or `timedOut`. During a slow-down, or while the other lookup is out, the supervisor answers at once without asking the add-on. A list of saved SoundCloud songs asks the same way when it plays, one song after another. The host answers for a SoundCloud song that an answer named since Banana started itself, without asking the add-on.
- `providerArtist { source, ref }` and `providerCollection { source, ref, cover? }` ask an add-on with `browse` for a page. The answers have the same names: `providerArtist { source, query_id, artist, tracks, credits, dates, collections, failed, problem }` and `providerCollection { source, query_id, collection, tracks, credits, dates, failed, problem }`. `credits` and `dates` are as in a search. A collection may have `artists` and `releaseDate`. When `failed` is true, `problem` says why if that is known: `offline`, `rateLimited`, `notFound`, `signedOut`, `timedOut`, or `off` when no running add-on serves pages for the source. With `cover: true` the page only wants the picture of an album or playlist: the add-on is asked the same way, but the answer has no `tracks`, and only `index` 0 follows in `providerBrowseArt`. Banana uses it for Spotify playlists that come without a picture.
- `providerArtistTracks { source, ref, cursor? }` from the page asks for one page of all an artist's tracks, newest first, whether or not they are on a release. The `ref` can also be the link of an album or playlist, and then the page lists that release's songs in its own order: a release page does this for a release whose `providerCollection` answer held fewer songs than its `trackCount` (an answer holds at most 50), and Play, Shuffle or a click on one of its songs loads the rest into the queue, up to 40 pages. Nothing changes for an add-on that did not list `browseTracks`: the page shows the songs of the answer and says how many there are. It has no `cursor` for the first page, and then the `next` of the page before. The answer is `providerArtistTracks { source, query_id, tracks, dates, next?, failed, problem? }`, with `dates` as in a search and `problem` as in `providerArtist`. When a later page of a Spotify playlist fails with `notFound`, because the add-on no longer knows that place, the page reads the list from the top again, once, and passes over the pages it has. `failed` is true at once when no running add-on of that source listed `browseTracks`, so the page keeps the tracks of its `providerArtist` answer. The answer has `partial: true` when the list has a gap the page cannot fill: a page cut to fit one message (it has no `next`, because the page after it would start past the tracks that were left out) or a page the add-on called `incomplete`.
- `providerLibrary { source, list, cursor? }` asks for one page of a list of the signed-in account. The answer has the same name: `providerLibrary { source, query_id, list, tracks?, credits?, collections?, artists?, next?, partial?, failed, problem? }`, with only the kind that `list` holds. `credits` is as in `providerSearchResults`, for `tracks`. `partial` is as in `providerArtistTracks`, `problem` as in `providerArtist`; `signedOut` also means the service no longer takes the sign-in. Its pictures follow in `providerBrowseArt`, where `index` 1 is the first entry and all are 300 px. For `spotify` the host answers at once with `failed: true, problem: "off"` and asks the add-on nothing while the `spotifyLibrary` setting is off. That setting is in the settings snapshot and `setSetting`, is saved in `prefs.json`, is off in files from before it, turns on with `addonAccount` sign-in for `spotify-librespot` and off with its sign-out.
- `providerHome { source, shelf }` asks an add-on with `home` for one shelf of Home. `shelf` is `trending`, `picks`, `recent`, `feed` or `forYou`; the last three need the account signed in. The answer is `providerHome { source, query_id, shelf, tracks?, rows?, failed, problem? }`: `picks` fills `rows`, each a `title` and its `collections`, and the others `tracks`. Its pictures follow in `providerBrowseArt`, where `index` 1 is the first track, or the first playlist counting row after row. For `soundcloud` the host answers at once with `failed: true, problem: "off"` and asks the add-on nothing while the `soundcloudHome` setting is off. That setting and `soundcloudHomeHidden` are in the settings snapshot and `setSetting` and are saved in `prefs.json`. Both are off in files from before them. A first install of `soundcloud-web` turns `soundcloudHome` on, and uninstalling it turns both off. To the add-on the request is `home { id, shelf }`, answered with `home { id, tracks?, rows? }`, at most 50 tracks, 3 rows and 20 playlists a row.
- `providerRelated { source, ref }` asks for songs similar to the track at `ref`, which Autoplay and a search pick add to Up next with `appendAutoplay`. The answer is `providerRelated { source, query_id, tracks, failed }`; no songs is an ordinary answer. `failed` is true at once when no running add-on of that source listed `related`. Pictures follow in `providerBrowseArt`, where `index` 1 is the first of `tracks`.
- For Spotify the page asks for `likes`, when Liked songs shows them, and shows them there under Spotify, with the same **Show more** and limits. **Play all**, **Shuffle** or a click on one of them also reads the pages not shown yet, one a second, up to the same 40 pages, and adds them to the list that started (`ui/js/spotifyRun.js`). An add-on that does not list `library` is never asked, and Liked songs says its likes don't show yet.
- It asks for `playlists` as soon as the add-on is signed in, if that add-on also lists `browseTracks`, and reads up to 10 pages. Each playlist is a sidebar row that opens a playlist page: a `collection` with a `spotify:playlist:<id>` ref, with the first songs. More come through `artistTracks` after **Show more songs**, or after **Play**, **Shuffle** or a click on one of its songs: then the rest of the playlist is read a page a second, up to 2,000 songs, and added to the list that started. Reading stops at another choice, when the list is cleared, the library is hidden, the account changes, or Spotify refuses or asks to wait (`ui/js/spotifyRun.js`).
- Banana answers every Spotify `library` request, and a `collection` or `artistTracks` request for a `spotify:playlist:<id>`, as failed with `problem: "off"` without asking the add-on while the listener has not chosen **Show my Spotify library**.
- For SoundCloud the page shows liked songs on Liked songs, playlists in the sidebar and on Library, and followed artists on Library, each marked SoundCloud. It reads the playlists when the account signs in (up to 10 pages of each list), and likes and artists when their page opens, with **Show more** for the next page (up to 40). They stay apart from Banana's own likes and playlists, live in the page's memory only, and are dropped at the click on Disconnect, when the account changes and when the add-on stops. `localStorage` never holds them.
- `providerBrowseArt { source, query_id, covers }` follows a `providerArtist`, `providerCollection` or `providerArtistTracks` answer the same way. A `providerArtistTracks` page has no picture of its own, so its `index` starts at 1 for its first track. `index` 0 is the page's own picture (the artist's avatar, or the release's cover), then come the `tracks` in order, then an artist's `collections`. The page's own picture and the releases may be up to 512 KiB, and SoundCloud's are downloaded at 500 px; tracks are 300 px. A release without a picture shows the artist's avatar, and a release page without one shows a track's. A newer request does not stop them, because the page keeps what it loaded.
- One page message holds at most 64 KiB of JSON. When an add-on's tracks do not all fit in one `providerSearchResults`, Banana keeps as many of the first ones as fit and leaves out the rest. Fifty tracks with title, artist and album at 512 bytes each come to about 107 KB, so with very long text expect fewer than 50. Short text is never cut.

Without the supervisor (outside the desktop app) these page operations are refused.

## Intended for now

These differ from the first design on purpose and will change when the work that needs them lands:

- When two add-ons serve one source, the one that runs first keeps it. At startup that is the one whose folder name sorts first. There is no setting to choose yet.
- `LOCALAPPDATA`, `TEMP` and `TMP` are set for the add-on, pointing inside its own AppContainer folder, because Windows does not start an AppContainer process without them. Banana's own values are never passed on.
- The official SoundCloud search does not yet take precedence over a SoundCloud add-on. That rule comes with the official search, so neither replaces the other today.
- `resolve` can be declared in the manifest and `hello`, but Banana does not send that request yet.

## Writing an add-on

- A folder with `addon.json` as above, including your own disclaimer.
- A Windows x64 `.exe` that speaks the protocol on standard input and output: answer `hello` within 5 seconds, serve what it declared, and exit on `shutdown` or when its input ends.
- It must work inside an AppContainer with only internet access. It cannot read user files, so keep state in `BANANA_ADDON_DATA`.
- It runs without a console. If it starts a console program, it must do that with `CREATE_NO_WINDOW`, or Windows opens a window for it.
- An add-on with `account` answers `signIn` straight away and finishes the sign-in in the background.
- An add-on with `play` answers controls quickly and reports the position from its player, not from a timer of its own.
- A SoundCloud add-on sends every track with a public `permalink`, a title and the uploader. Banana plays it through the widget.

## Publishing a release

This is how an official add-on reaches the **Install** button. Publish a full GitHub release (not a draft or a pre-release) tagged `v<version>`, with these assets and no archive:

- every file of the add-on folder, each as its own asset
- `banana-addon.json`, the file list
- `banana-addon.json.sig`, the signature over that list

```json
{
  "schema": 1,
  "id": "soundcloud-web",
  "version": "0.1.0",
  "files": [
    { "asset": "banana-soundcloud.exe", "path": "bin/banana-soundcloud.exe", "size": 3609600, "sha256": "a75c..." },
    { "asset": "addon.json", "path": "addon.json", "size": 524, "sha256": "9112..." }
  ]
}
```

| Field | Rule |
|---|---|
| `schema` | `1`. Unknown fields are refused. |
| `id` | The add-on's id in Banana's list. |
| `version` | The same as in `addon.json`. Use dotted numbers, such as `0.2.0`, so Banana can tell which is later. It must be at or above the add-on's `min_version` in Banana's catalog, or the release is refused with `tooOld`. |
| `files` | 1 to 32 entries. One of them must have the path `addon.json`. |
| `asset` | The asset's name on the release: ASCII letters, digits, `.`, `_` and `-`, not starting with `.`, at most 100 characters. |
| `path` | Where the file goes, with `/`: ASCII letters, digits, spaces and `._-+`, at most 200 characters. No Windows device names, no part ending in a dot or space, no two paths that differ only in letter case. |
| `size` | In bytes. At most 64 MiB for one file and 128 MiB for all. |
| `sha256` | 64 lowercase hex characters. |

The tag may hold ASCII letters, digits, `.`, `_` and `-`, at most 40 characters. The list is at most 64 KiB.

The signature is the raw 64-byte Ed25519 signature over the exact bytes of `banana-addon.json`, so the file must not be reformatted after signing. Both official add-ons use one key. Its private half stays out of the repositories, in a release secret. Its public half is `PUBLIC_KEY` in `catalog.rs`, so changing the key, or adding an add-on to the list, needs a new Banana release.
