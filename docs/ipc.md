# Messages between the page and the app

The page and the Rust side talk only through JSON messages. The types live in `crates/banana-ipc`, and the page side lives in `ui/js/host.js`. Both sides check every message against fixed lists and limits, so a change here always touches both.

## Messages

**From the page.** `crates/banana-ipc/src/bridge.js` is injected into the page before it loads, and only runs on the page's own origin: `https://banana.localhost` on Windows, `banana://localhost` on macOS. `UI_ORIGIN` in `bridge.rs` beside it holds that address for the build's system, and Rust passes it to the script. The script defines a frozen `window.banana` object with one method per allowed operation. A call such as `window.banana.next()` posts this envelope through `window.ipc.postMessage`:

```json
{"v": 1, "id": 7, "sender": "ui", "op": "next", "payload": {}}
```

- `v` is the protocol version, `PROTOCOL_VERSION` in `crates/banana-ipc/src/lib.rs`. Any other version is rejected.
- `id` counts up from 1 for each message.
- `sender` is `ui` for the page. The enum `Sender` also has `player` and `shell` for messages that come from inside the app, and `decode` rejects a message whose sender does not match the channel it came in on.
- `op` must be one of the `OpName` variants, and `allowed(sender, op)` must accept it for that sender.
- `payload` is always an object. Operations in the `emptyOps` list in `bridge.js` send `{}` no matter what the caller passes.

`appendAutoplay` takes a `track` Banana chose itself (Autoplay or related songs). It joins the end of the queue with the `auto` origin, without a notice or an Undo step. A related song after a search pick is sent with `related: true` and gets the `related` origin, which behaves as `auto` and differs only in its mark on the page, also after a restart. The next `playNow` or `startCollection` takes those songs out of Up next, and one Undo brings back the song and queue before it. Moving one with `move` or `moveTo` makes it `queued`.

For a drop in Up next, `insertBefore` takes `tracks` in display order and `before`, the ID of the queue entry after the drop line. A missing or null ID appends. A stale ID, an empty list or a track the host cannot prepare rejects the whole edit. Each track goes through the same checks as `addToEnd`. The host assigns new entry IDs. Inside a collection, the `inserted` origin keeps its source and group for reordering without inventing an album position. The `inserted` notice includes a count, a one-based position and one Undo token. The page asks for a smaller selection if the payload exceeds 65,000 bytes.

A list the host has no collection for, such as a playlist made in Banana, Liked songs or a filtered table, starts with `startList`: `{"list":3,"source":{"kind":"playlist","id":"p1","title":"Mine"},"tracks":[...]}`. The first track plays now and the others become the collection lane, so Repeat all and Shuffle work as for an album. It replaces what was left of the collection before it without a question, and the `started` notice carries the Undo token. Songs from Play next and Add to queue stay. The page sends at most 200 songs or 60,000 bytes per message, and the rest with `extendList`: `{"list":3,"tracks":[...]}`. When the listener clicked a song in the middle, the songs before it go last with `"earlier":true`: the first round leaves them out, and Repeat all plays them from the second round on. `list` is a number the page picks for each start. `startList` and `startCollection` carry `"picked":true` when the listener clicked the song itself and not Play or Shuffle: that song stays with its error when it can't play, instead of giving way to the next one. The host ignores songs for a list that was cleared, undone or replaced. A track the host cannot prepare is left out, and a message with none left is rejected.

Play and Shuffle on a SoundCloud artist or release use the same two messages, and Add to queue there uses `insertBefore`. The host takes a SoundCloud song from the page only when an add-on listed it, and queues its own copy of the title and uploader, so no song waits for a lookup. The host keeps the last 5000 songs that add-ons listed. An entry's cover comes as `artUrl` on the entry; covers that arrive later bring a new snapshot, at most one per tick. SoundCloud's player loads a song when it is its turn. A song of a list that cannot play is passed over, and the third failure in a row stops playback.

For a selection in Up next, `removeMany` takes `{"entries":[7,9]}`. Each ID names one queue occurrence. The host rejects the entire edit if any ID repeats or is no longer upcoming. A successful edit sends one `removedMany` notice with the count and one Undo token for the whole selection. Single rows still use `remove`.

Decoding has two stages: first the envelope with the payload left raw, then a typed payload struct for that operation. Every struct uses `deny_unknown_fields`, so an extra key fails the whole message. The result is an `Inbound` value that `Router::handle` in `crates/banana-host/src/lib.rs` acts on.

A `snapshot` holds the whole state of the player and as much of Up next as fits one message; `upcomingCount` is the real number of songs, and the page says how many more there are. It is sent when something in it changes. While a song plays or the seek bar is dragged only the place moves, so the host sends `position` instead: `{"entry":7,"position_ms":61250}`, about four times a second. For a local song the report can wait up to a quarter second before it is sent, so it may carry `age_ms`: how long ago the sound was at that place, at most 1000. The page then counts its clock from that moment. It is left out when the place is from now. The page ignores one for any other entry than its current one, because a new song always comes in a `snapshot`.

When Apple Music answers a queued song with another catalog id (the song was withdrawn and published again), the host gives every row of that song the new id and checks it again. Those rows, in Up next and in history, then carry `movedFrom`: the identity they were queued with, such as `{"catalog":"123"}`. It stays on the row after later moves, through Undo and in each new round of Repeat all, and is left out when the row never moved. The host keeps it for at most 512 rows. The page uses it to find the song it already lists under the old id, so the row in the Apple library or a playlist shows as playing and the play bar heart is that row's heart, and to move the song's [lyrics timing](#lyrics-timing) to the new id. It asks Apple nothing about the old id and changes no like or playlist.

**To the page.** The router answers with `Outbound` values. Each one is serialized as `{"op": "<name>", "payload": ...}` and delivered by running `window.__bananaReceive(<json>)` in the page. `to_ui_script` in `crates/banana-ipc/src/bridge.rs` builds that script and escapes `<`, `>`, `&` and the two Unicode line separators so the JSON cannot break out of it. `onBridge` in `ui/js/host.js` switches on `op` and passes the payload to the module that owns it. Examples are `snapshot` (the queue), `position` (the place in the song that plays), `libraryBegin` and `libraryPage` (the library in pages), `settings`, `notice` and `searchResults`. `Outbound::Player` carries commands for a player and never reaches the page. What the router says while the page still loads waits in the shell from the page's first message on (`EarlyAnswers` in `crates/banana-desktop/src/bridge.rs`). It goes out when the load has finished, right before the window shows.

```mermaid
sequenceDiagram
    participant P as Page (host.js)
    participant J as bridge.js
    participant S as Shell (bridge.rs)
    participant R as Router
    P->>J: window.banana.op(payload)
    J->>S: postMessage({v, id, sender, op, payload})
    S->>S: admit: origin, size, rate
    S->>R: decode: version, sender, allowlist, payload schema
    R-->>S: Outbound values
    S-->>P: window.__bananaReceive({op, payload})
```

## Limits

| Limit | Value | Where |
|---|---|---|
| Largest message | 65,536 bytes (`MAX_FRAME_BYTES`) | `crates/banana-ipc/src/lib.rs` |
| Search query | 256 bytes (`MAX_QUERY_BYTES`) | same file |
| Page message rate | a burst of 240, then 120 per second | `RateLimiter` in `crates/banana-ipc/src/bridge.rs` |
| Listeners on `window.banana.onMessage` | 8 | `bridge.js` |

`admit` in `bridge.rs` rejects a message from another origin, a message over the size limit and a message over the rate limit before anything decodes it. Inside the app, a frame is the JSON body behind a four-byte little-endian length.

Lists sent to the page are capped as well. Library data arrives in pages, and the Apple messages have their own `MAX_APPLE_*` caps in the same file.

Two messages change something in the listener's Apple Music account, and the page sends each only for a click. `appleFavorite` carries the catalog id of the song whose heart was clicked, `{"song":"..."}`. The host sends it on only while Apple Music is connected, only for a song it gave the page, and with at most four of the two messages waiting (`APPLE_FAVORITE_REQUESTS`). Every message gets one `appleFavorite {request, result}` back, where `result` is `added`, `refused`, `appleBusy`, `appleUnavailable`, `notListed` or `unconfirmed`. Nothing sends a like a second time by itself: `unconfirmed` means that Apple may have it. A lost connection, an expired sign-in, a sign-out or a change of account ends every waiting one of both messages: with `unconfirmed` when the worker already had it, else with `appleUnavailable`.

`appleLibraryWrite` is the other one. `action` is `addToPlaylist {playlist, songs}`, `newPlaylist {name, songs}`, `saveSongs {songs}`, `saveAlbum {album}`, `favorite {item}`, `favoriteArtist {artist}`, or one of the three that take a favorite back: `unfavoriteSong {song}`, `unfavorite {item}` and `unfavoriteArtist {artist}`. Four more edit a playlist: `removeFromPlaylist {playlist, row}`, `renamePlaylist {playlist, name}`, `deletePlaylist {playlist}` and `reorderPlaylist {playlist, row, after}`. `row` is the occurrence key of a row in that playlist's page. Removing takes out every copy of its song. A new order puts only that row right behind the row `after`, or first when `after` is null. Songs are catalog ids the host gave the page, at most 100 (`MAX_APPLE_WRITE_SONGS`), and a name has at most 100 characters. `playlist`, `album` and `item` (a catalog album or playlist) are references of cards, and `artist` is the catalog id of an artist the host gave the page. The Apple worker resolves the references and adds songs to a playlist only when Apple marked it as editable (`canEdit`), which a card shows as `canAdd: true`. Removing a song, a new order and renaming need the same mark, and deleting needs `canDelete`, shown as `canDelete: true`. Before a rename the worker reads the playlist's description and visibility and sends them back unchanged; without them it sends nothing. Before a new order it reads everything the playlist holds, because Apple replaces the whole list. It sends nothing when the list does not start with the rows the page shows (`notListed`). It sends nothing when the list does not show yet what Banana changed in the last two minutes, when a song was added in that time to a playlist the page had not loaded whole, or when the playlist may have been made here with songs in that time (`appleBusy`), and nothing when the list is longer than 500 entries, cannot be read whole, or takes more than one page without a total (`cannotReorder`). After a change made here it waits a moment and reads up to three times, since Apple can answer with an old list. The answer is one `appleLibraryWrite {request, result}` with the same results as a like, `removed` for a favorite taken back, a song removed or a playlist deleted, `renamed`, and `moved`. The page sends an `unfavorite...` only for a click on Unlike, Remove or Unfollow, never because a like is missing. After an unclear answer to `unfavoriteSong` the worker looks the song up once: `removed` if it is no favorite, else `unconfirmed`. After an unclear answer to `addToPlaylist` the worker reads the playlist once and looks for the songs at its end. If they are there the result is `atEnd`, because they may have been there before, else `unconfirmed`. Nothing is sent a second time.

The add-on operations (`providerSearch`, `providerSearchCatalog`, `providerLookup`, `providerArtist`, `providerCollection`, `providerArtistTracks`, `providerLibrary`, `providerHome`, `providerRelated`, `setAddonEnabled`, `installAddon`, `uninstallAddon`, `addonAccount`, `openAddonSignIn`, `checkAddonUpdates`) and messages (`addons`, `providerSearchResults`, `providerSearchCatalog`, `providerLookup`, `providerSearchArt`, `providerArtist`, `providerCollection`, `providerArtistTracks`, `providerLibrary`, `providerHome`, `providerRelated`, `providerBrowseArt`) take their limits from `crates/banana-addon`: a 120-byte query, a 500-byte page reference, a checked source name and add-on id, at most 50 tracks and 50 releases per answer, and at most 10 artists and 10 albums or playlists per `providerSearchCatalog`. Each entry of `addons` carries `enabled`, and may carry `update: true`, a `problem` or a `notice` code from a fixed list. The `addons` message carries `can_check_updates: true` while an official add-on is installed, and `checking_updates: true` while a check asked for with `checkAddonUpdates` runs. With the `autoUpdate` setting off the host checks for add-on updates only on that operation. An account waiting in Banana's SoundCloud sign-in window has `window: true`; the session that window captures goes only to the add-on's standard input, never to the page. Banana offers that window to the add-on in its own `hello` (`signInWindow: true`), not over this IPC. After a failed SoundCloud session restore the account can be signed out with `problem: sessionRestoreFailed`. Settings then offers to forget the saved session through `addonAccount`. When an uninstall stops because the kept SoundCloud session could not be deleted, the entry's `problem` is `sessionNotRemoved`. `providerArtist` may carry `shelf: true` when Home asks for the page by itself, for a shelf, and `providerCollection` carries `cover: true` for a cover read. For 5 minutes after a service asked Banana to slow down, the supervisor answers those two as `rateLimited` itself. A page the listener opens, and Home's Try again, still go to the add-on. `providerLookup {source, ref}` looks up one song when the listener presses a song Recently played kept from an earlier run: the host plays an add-on song only once an add-on's answer named it, and a kept song comes back with none. The answer `providerLookup {source, query_id, track, problem}` lets `track` play; it is answered at once with `rateLimited` during a slow-down and with `timedOut` while another lookup is out. The router only queues the operations for the add-on supervisor. See [addons.md](addons.md).

The Soloist operations (`soloistState`, `soloistPick`, `soloistKey` with `key`, `soloistPair`, `soloistCancel`, `soloistRemove`, `setUseSoloist` with `on`, `soloistGuideClosed`, `openSoloistPage` with `page`: `download` or `key`) set up and switch Spotify Soloist (see `crates/banana-desktop/src/soloist`). The host answers each, and every change, with a `soloist` message: `state`, `problem`, `useSoloist`, `program`, `keySaved`, `paired`, `buildDate`, `daysLeft`, `refused` and `needsSetup`. It carries no key, account or file path. The page never sends a path or an address: the host opens its own file dialog and its own two Spotify pages. The key is at most 4096 bytes, prints redacted and is passed to Soloist on standard input only.

## Stations

`appleStation {station}` asks for the next songs of an Apple Music station. `station` is the reference of a station card in an `appleBrowsePage` shelf, never Apple's own id. The answer is `appleStation {request, tracks}` with at most ten catalog songs, or `appleStationFailed {request, code}` with the codes of `appleMixFailed`. The songs join the allowlist, and the page queues them with `startList` and `extendList` like any other list (`ui/js/appleStation.js`). Apple counts them as handed out, so the page asks only for a click or when three or fewer are left in Up next, and nothing on the way repeats a question that failed. Only stations made of songs become cards. Live radio is a stream and is left out.

A shelf can carry `artist`, a catalog artist card with its `catalogId`, when Apple's title names one thing and a lookup says it is an artist. The page then opens the artist from the heading.

## Missing music folders

The settings snapshot may list `missing`: the entries of `folders` the last scan could not reach, such as a folder on an unplugged drive. Their songs stay as that folder was last seen. Removing the folder removes them. The field is omitted when every folder is there.

## A settings file that can't be used

When `prefs.json` is there but can't be read or parsed, the host starts with the defaults, with online lyrics off and the update check off if the file still says so. It copies the file to `prefs.json.damaged` before the next change saves over it, and sends `settingsReset` (no payload) once, when the page has loaded. The page owns the wording.

## Output device

`setSetting` with `key: "outputDevice"` and a device id from `settings.audioOutput.devices` (or an empty value for the Windows default) chooses the device for every source. `settings.audioOutput.webFallback` lists the web players, `appleMusic` and `soundcloud`, that play on the Windows default although another device is chosen. It is empty when nothing is wrong.

Those two players are web pages and cannot take a Windows device id, so the router names the device (`WebOutput` in `banana-playback`): its Windows name and its place among devices with the same name. Before that it opens a shared stream on the device, and a device that refuses (one another program holds for itself) is not handed on, because Chromium would report success and stay on the default. The Apple helper takes it as its `output` command and SoundCloud's player page passes it into the song frame. Both run `apps/apple-player/web/output.js` and answer whether they use the device.

## Crossfade

A `snapshot` carries `crossfade_ms` while the current local song fades in over the end of the one before it: how long that mix lasts, counted from the start of the song. The audio engine reports it as the listener hears the mix begin, so the first snapshot of the new song already has it. The field goes away when the mix is over, on a seek and when Crossfade is switched off. The page fades the covers with it and keeps no clock of its own.

## Covers of liked SoundCloud songs

Banana keeps no picture address for a liked SoundCloud song, so the page sends `soundCloudCover {link}` for each such row on screen that has no cover. The answer is `soundCloudCover {link, art_url}`, where `art_url` is a local art path, or null when the song gets no cover. The host reads three at a time and holds at most 32 more.

## Lyrics

`lyricsSearch {query}` asks for local songs whose lyrics hold the query's words in a row, the last one possibly half typed. The answer is `lyricsMatches {queryId, songs, done}`: at most 30 `{id, line}`, where `line` is the line of the lyrics that matched. Lyrics are first read when this message first arrives, so `done` is false and more answers follow until every song has been read.

`requestLyrics {entry}` asks for the lyrics of the queue entry that is playing. A request for any other entry is dropped. The answer is `lyrics {entry, lyrics, online?}`, where `lyrics` is null when Banana has none. Otherwise it names its source (`file`, `tags`, `lrclib` or `appleMusic`) and holds either `synced`, a list of `{atMs, text, words?}`, or `plain`, a list of lines. `words` is there only when the time of each word is known: `{from, atMs, endMs?}` in order, where `from` is the word's place in `text` in UTF-16 units.

For a local song the app reads the lyrics on a thread of their own, from the file's tags or a `.lrc` file beside it. Synced lyrics win over plain ones. A song found to have none is read again when the page asks again, so a `.lrc` file added while it plays is picked up. Banana never writes to either file. The limits (file size, line count and line length) are constants in `crates/banana-core/src/lyrics.rs`.

Word times come from Apple Music, or from LRCLIB in the `lyricsfile` of the same answer, so nothing more is asked. `crates/banana-core/src/lyricsfile.rs` reads that file's one layout and drops the whole file at anything else, or over its limits. LRCLIB's lines and its word times are often two versions made by different people. The lines stay the ones that are shown, and a line gets word times when the file has the same words within half a second of it. If fewer than two thirds of the lines agree, no line gets any. A line with word times starts when its first word does.

With the `onlineLyrics` setting on, a song with no lyrics of its own is looked up on LRCLIB (`GET https://lrclib.net/api/get`, `crates/banana-api/src/lrclib.rs`). The first answer then carries `online: "searching"` and no lyrics. The app does not wait for the page: with the setting on it looks up the current song as soon as it plays, and then the next song in Up next, with lyrics open or closed. A song LRCLIB does not know by its exact names gets one search (`GET /api/search` with the title and the first artist), as a request of its own that a newer song goes before. A hit counts only if `lrclib/same_song.rs` finds it to be the same recording: the same title and version notes, the same artists (or a guest missing on one side of the same album) and a length within 2 seconds. A `requestLyrics` for a song already looked up is answered at once. Otherwise a second `lyrics` message follows if the entry is still current. A song skipped before its request goes out is not sent. `online: "unreachable"` means LRCLIB could not be asked, including while it has asked Banana to wait. A local file is looked up only when its tags name both a title and an artist. The Discord card's live lyrics (`discord` and `discordCard.liveLyrics` both on) use the same answers; with `onlineLyrics` off they have only the song's own lines.

When LRCLIB has nothing for an Apple Music song and the listener is signed in to Apple Music, the app asks Apple for that song's own lyrics before it answers (`songLyrics` in `apps/apple-player/PROTOCOL.md`, `crates/banana-desktop/src/apple/worker/lyrics.rs`). That happens once for each song and only while it is current or next. `crates/banana-core/src/ttml.rs` reads the TTML Apple sends. A refusal, a timeout or a text that cannot be read is the same as no lyrics; after Apple refused a question none is sent for 10 minutes. Up to 50 answers stay in memory until the account changes or Banana closes. The Discord card never shows lyrics from Apple Music.

### Lyrics timing

The listener can show a song's synced lyrics earlier or later (`ui/js/player/lyricsOffset.js`). The desktop host keeps up to 512 of these timings in local preferences, the oldest dropped first. `requestLyricsOffset {key}` reads one and `setLyricsOffset {key, ms}` changes it. Both reply with `lyricsOffset {key, ms}`, the saved value, 0 when there is none. `ms` is a whole number of milliseconds, positive for earlier, like an LRC file's `[offset:]`. The host rounds it to 250 ms steps and keeps it within 10 seconds either way; 0 removes it. The key names the song in a way that stays the same after a restart: `local:` with the library ID, `apple:` with the Apple Music catalog ID, `spotify:` with the track ID, `soundcloud:` with the sound's link or `addon:` with the add-on's name and ID. It is at most 256 bytes of printable ASCII, without spaces, quotes or backslashes. A song with none of these, and the browser preview, keep the timing until the page closes. For an Apple song with `movedFrom`, the page also asks for the timing of the old ID. It saves that one under the new ID when the new ID has none, then sets the old ID's to 0.

## Playlist genres

A library playlist track row in `appleBrowsePage` may include `genreNames` with up to eight Apple genre names, each at most 96 bytes. A local library song may carry the same field with its one file tag, and `performer`, the track artist, when it differs from the album artist that `artistId` names. Lists, search and playback show `performer` in that case. Empty lists are omitted. Pages without these fields still load normally.

An Apple album song row may include `popular: true` when Apple marks the song as popular on that album. It is omitted otherwise.

For a successful Apple library playlist read, the host may send `applePlaylistGenreKey {id, generation, key}` just before `appleBrowsePage`. The page accepts it only for the pending playlist request in the current Apple generation. The key is 64 lowercase hex characters. Windows Credential Manager holds the per-install HMAC secret. The key message contains no Apple playlist ID, name, or browse reference.

The desktop host keeps up to 512 playlist genre choices in local preferences. The page reads one label with `requestPlaylistGenre { key }`, and changes or removes it with `setPlaylistGenre { key, genre }` (a null genre removes the choice). Both operations reply with `playlistGenre { key, genre }`. The browser preview uses its own local store. Each Apple choice stores only its opaque key and genre. Sign-out clears the browse data and leaves the choices on disk. Apple gives a playlist a new library ID if it is removed and added again. That new library entry has no saved genre.

An older page ignores the key message. With an older host, the Apple playlist page still opens and omits the editable chip.

## What the listener made

Likes, playlists, folders, follows, play counts, page settings and layout live in the page's `store` (`ui/js/state.js`). The window runs in private mode, so the browser's own storage does not outlive a quit. The host keeps this state in `listener.json` in the data folder.

- **Saving.** The page sends the whole document with `saveListenerData {save, part, parts, text}`. `text` is a piece of the JSON, because a message holds 65,536 bytes at most. Parts arrive in order, up to 512 of them and 8 MiB in all. The host answers each complete document with `listenerSaved {save, state}`: `saved`, `failed` (the disk refused it and the host tries again), `resend` (a part is missing), `tooLarge`, `refused` or `off`.
- **On disk.** `ListenerFile` in `crates/banana-store/src/listener.rs` writes `{"version": 1, "data": {...}}` to a temporary file and renames it, at most once a second and once more when Banana closes, also when Windows signs out or an update closes it. `listener.backup.json` is an older good copy, renewed at each start and every ten minutes of changes.
- **Reading.** The page imports `js/saved.js`. In the repository that file is empty, for the browser preview. The desktop answers the same address with `{state, data}` from memory, always the newest document, so a web view that is rebuilt after a crash loses nothing.
- **Damage.** A damaged or oversized file is renamed to `listener.json.damaged` and the backup takes its place. A file from a newer version, or one Windows will not open, is left alone and nothing is saved in that run. The page tells the listener in each case.
- **What may go in.** `LISTENER_KEYS` in the same file lists the allowed top-level names, and the host drops every other name. Account names, tokens and rows that a provider account returned do not belong here. To save something new, add its name to `LISTENER_KEYS` and to `listenerDocument` in `state.js`; a test compares the two. Ids made up for one run (`x1`) are left out, because they name another song after a restart.

## Newer versions

`checkForUpdate`, `dismissUpdate` and `openReleasePage` take no payload. The answer is `updateStatus {state, version?, dismissed}`, where `state` is `idle`, `checking`, `current`, `available`, `noRelease` or `failed`. It is also sent after `requestSettings`. Only a host that can ask GitHub sends it; otherwise `autoUpdate` stays in the `locked` list of the settings. The page never sends or receives an address: the desktop builds the release page from its fixed repository and the version.

## Color themes

`requestThemes` asks for the color themes in the `themes` folder of the data folder. The answer is `themes {themes, refused, more}`:

- `themes` holds the usable ones: `{id, name, author, version, base, colors}`. `base` is `dark` or `light`, and `colors` maps a CSS variable to `#rrggbb` or `#rrggbbaa`.
- `refused` holds the folders Banana can't use: `{folder, problem, detail?}`. `problem` is `badId`, `noFile`, `tooLarge`, `badFile`, `wrongId`, `badText`, `unknownVariable`, `badColor` or `lowContrast`, and `detail` names the variable or field.
- `more` is true when the folder holds more than the 24 that are read.

`openThemesFolder` takes no payload and has no answer. The desktop opens its own `themes` folder in Explorer and makes it first when it isn't there; the page never sends or receives a path.

The page asks for the themes when its window gets the focus, at most once a second. For the first frame it imports `js/installedThemes.js`: in the repository that file is empty, and the desktop answers its address with what the folder held at the start. The chosen theme's `id` is saved with the page settings as `themePack`. The limits and the list of variables are in `crates/banana-desktop/src/themes.rs`.

## Theme gallery

`requestThemeGallery` takes no payload. The page sends it when the listener opens the gallery or asks to try again. `installTheme {id}` installs or updates a theme of the downloaded list, and `removeTheme {id}` removes an installed one. The answer to each is `themeGallery {status, themes, answered?}`:

- `status` is `loading`, `ready`, `unreachable`, `failed` or `newer`.
- `themes` holds `{id, name, author, state, preview?}`. `state` is `available`, `installed`, `update`, `own` (the themes folder has one of the listener's own with this id), `broken` or `newer`. `preview` holds the colors of the small picture: `bg`, `side`, `bar`, `card`, `text`, `text2` and `accent`.
- `answered` comes with the answer to an install or remove: `{id, problem?}`, where `problem` is `full` or `notWritten`. A `themes` message is sent before it.

The page shows the gallery only when `js/installedThemes.js` says `GALLERY` is true. The switch, the limits and the checks are in `crates/banana-desktop/src/theme_gallery.rs`.

## Listen together

The app calls it "Mash". The code keeps the older name.

Only builds with the `listen-together` feature of `banana-desktop` have this (the installer builds it since 0.2.0); a build without it carries none of it. Its button in the player bar (between the Now playing button and the volume) and the panel above it are a second injected script (`crates/banana-desktop/assets/listen/panel.js`), not a file in `ui/`. The script uses the page's own modules for the cover, the toast and the zoom, and does not use `window.banana`. It posts its own frame, `{v: 1, id, sender: "ui", op: "listenTogether", payload: {do}}`, with `do` one of `host`, `join` (with `code`), `leave` or `status`. A guest's Add to queue is `add`, one message for each `song`: `local` with the id of a song from this PC (it stays there: the core holds a song back that is named after its file), `follows: true` while more songs of the same press come, and `left` on the last one, the number of songs the page left out because a host takes ten a minute from one guest. `bridge.rs` takes it before the router does. The answer is the panel's status, passed to `window.__bananaListen(status)`: `state` (`off`, `waiting`, `joining`, `together` or `ended`), `role`, `code`, `connected` (the host's guests on paired, open links), `left`, `title`, `artist`, `missing`, `unshared`, `offMs`, `reason` and `added`. `added` comes once the host answered for every song of a press, as `{n, of, taken, why}`: `taken` of the `of` songs are in the host's queue, and `why` (`hostOnly`, `notFound`, `tooMany`, or `untitled` and `unshared` for songs that didn't leave this PC) is there when all the others stayed out for that one reason. The network messages between two Bananas are in `crates/banana-listen/src/wire.rs`. A guest that can't play the host's song from the host's own service searches its other services for the same recording (`Lookups` in `crates/banana-desktop/src/listen.rs`, `pick_recording` in `crates/banana-listen/src/matching.rs`). The status then has `why: "noRecording"` when none of them had it.

Inviting a friend to a Mash needs the `accounts` feature as well. The account script's status then has `mash`: `online` (the handles of friends who are online), `invited` (the friend invited to the Mash that waits) and `invites` (invites that came, each `{id, handle, name, pic}`). The script passes these to the panel as the `banana-mash` event, with each online friend's name and `pic`. A `pic` is `face:1` to `face:6`, one of the website's drawn faces, or the local `/art/` path of a picture the host fetched, or missing; `window.__bananaPic(el, person)` draws it. The panel and the Friends menu post account frames, `{v: 1, id, sender: "ui", op: "account", payload: {do}}`. `do` is `mashPopup` (with `on`, while the panel shows), `mashInvite` (with `handle`), or `mashJoin` or `mashNotNow` (with `id`, an invite's id). The code inside an invite never reaches the page. `mashJoin` names the invite, and the host joins with the code it opened itself (`crates/banana-desktop/src/account/mash.rs`, `crates/banana-listen/src/invite.rs`).

## Artist look

Spotify and SoundCloud artist pages can show the video, logo and banner that Apple Music has for the same artist, also for a listener without an Apple Music account. The switch is `appleArtistLook` in the settings message: `null` until the listener answers the question on the first such page, then `true` or `false`, changed with `setSetting`. A build without the feature (`APPLE_ARTIST_LOOK` in `crates/banana-host/src/artist_look.rs`) leaves the field out, and the page then asks nothing.

- `artistLook {source, artist, name, songs?, verified?}` is sent when such a page has the service's own answer. `source` is `spotify` or `soundcloud`. `artist` is the page's reference, `spotify:artist:<22 characters>` or `https://soundcloud.com/<user>`, and answers are kept by it, never by the name. `name` and each song's `title` are plain text of at most 200 characters, with at most 20 `songs` as `{title, durationMs?}`. `verified` is SoundCloud's own mark.
- The answer is exactly one `artistLook {request, banner?, logo?, motion?}`, where `request` is the envelope id. `banner` and `logo` are `/art/` paths. With `motion: true` the banner is left out, and the page asks for the video with `artistLookMotion {request, wide, still}`, `request` naming the look. That answer is `artistLookMotion {request, still?, video?}` with its own envelope id, like `appleArtistMotion`. When the video can't be had, `still` carries the banner if Apple has one. `artistLookMotion {}` without `request` drops the clip and gets no answer.
- An answer with none of them means the page stays as it is. That is the answer while the switch is not `true`, while the desktop can't ask, when more than 8 requests come at once, when a newer look waits behind this one (its page was closed), when the look takes more than 8 seconds, and when Apple has nothing or it is not clearly the same artist. A later visit may bring one, so the page asks again. Turning the switch off stops every look that waits or runs and drops every answer kept.

## Adding a command

A command from the page touches these places, in this order:

1. **`OpName`** in `crates/banana-ipc/src/lib.rs`: add the variant.
2. **`allowed`** in the same file: allow it for `Sender::Ui`.
3. **`parse_payload`** in the same file: add a payload struct with `deny_unknown_fields` and map it to an `Inbound` value.
4. **`bridge.js`**: add the name to `ops`, and to `emptyOps` if it takes no payload. `bridge_js_ops_exactly_match_the_ui_allowlist` in `crates/banana-ipc/src/tests.rs` fails if `ops` and the allowlist differ.
5. **The router**: handle the new `Inbound` value in `Router::handle`.
6. **The page**: call it through `send` in `ui/js/host.js`. No other file may use `window.banana`.

A new message to the page needs an `Outbound` variant and a matching `case` in `onBridge`. Add tests on both sides: decoding and rejection in `crates/banana-ipc/src/tests.rs`, router behavior in `banana-host`, and the page's handling in `tests/ui/`.

Remove a message only when both sides drop it in the same pull request.
