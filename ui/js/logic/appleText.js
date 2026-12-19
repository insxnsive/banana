/* ---------- Apple Music: what the page says ----------
   Plain text. The caller escapes it. Nothing here comes from the helper: the host sends closed enum values, and each
   value maps to a sentence written here. */

export const STATE_LINES = {
 notSetUp: 'Apple Music isn\'t set up on this PC',
 notInstalled: 'The Apple Music player isn\'t installed',
 starting: 'Starting Apple Music…',
 recovering: 'Starting Apple Music…',
 cdmUnavailable: 'Apple Music\'s protected playback isn\'t ready',
 unavailable: 'Apple Music isn\'t available right now',
 signedOut: 'Sign in to play Apple Music',
 connected: 'Connected'
};
export const SETUP_NOTE = 'Save an Apple Music developer token on this PC, then restart Banana. The steps are in the Apple Music setup notes.';
/* A token that is missing, expired or invalid at startup leaves Apple Music in a status-only mode until Banana restarts,
   so the card says what to do. Retry stays: once the player is live it works again. */
export const TOKEN_RESTART_NOTE = 'Save a new Apple Music developer token on this PC, then restart Banana. The steps are in the Apple Music setup notes.';
export const TOKEN_RESTART_REASONS = ['tokenExpired', 'tokenInvalid'];
export const SIGNING_IN_NOTE = 'Finish signing in in the Apple Music window.';

/* One calm sentence per reason, without the final full stop. */
export const REASON_LINES = {
 dataDirUnusable: 'Banana can\'t use the folder it keeps Apple Music data in',
 anotherInstance: 'Another copy of Banana is already running Apple Music',
 configureFailed: 'Apple Music couldn\'t finish starting up',
 tokenInvalid: 'The Apple Music developer token isn\'t valid',
 tokenExpired: 'The Apple Music developer token has expired',
 tokenExpiring: 'The Apple Music setup expires soon and needs a new developer token',
 helperFailing: 'The Apple Music player keeps stopping',
 noComponents: 'This Apple Music player can\'t load protected playback',
 cdmTimeout: 'Protected playback took too long to get ready',
 cdmRejected: 'Protected playback was turned down on this PC',
 signInCancelled: 'Sign in was cancelled',
 signInDenied: 'Apple didn\'t allow that sign in',
 signInUnsupported: 'This Apple Music player can\'t sign in',
 signInFailed: 'Sign in didn\'t work. Try again'
};
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
export const reasonLine = r => own(REASON_LINES, r) ? REASON_LINES[r] : '';

/* Search section lines. */
export const SEARCH_LINES = {
 notConnected: 'Apple Music isn\'t connected.',
 openSettings: 'Open Settings',
 searching: 'Searching Apple Music…',
 empty: 'No Apple Music matches.',
 unavailable: 'Apple Music isn\'t available right now.',
 busy: 'Apple Music is busy. Try again in a moment.',
 timeout: 'Apple Music didn\'t answer. Try again in a moment.'
};
/* Artist page lines. */
export const ARTIST_LINES = {
 title: 'Artist',
 loading: 'Loading from Apple Music…',
 notConnected: 'Apple Music isn\'t connected.',
 openSettings: 'Open Settings',
 retry: 'Try again',
 unavailable: 'Apple Music isn\'t available right now.',
 busy: 'Apple Music is busy. Try again in a moment.',
 timeout: 'Apple Music didn\'t answer. Try again in a moment.',
 notFound: 'Apple Music has no page for this artist.',
 notListed: 'This artist link is out of date. Search for one of their songs again to open it.',
 empty: 'Apple Music has no songs or albums for this artist.',
 songs: 'Top songs',
 albums: 'Albums',
 noSongs: 'No top songs.',
 latest: 'Latest release',
 fans: 'Fans also like',
 follow: 'Follow',
 following: 'Following'
};

/* Home and the Apple Music list pages. */
export const BROWSE_LINES = {
 section: 'Apple Music',
 local: 'On this PC',
 home: 'Home',
 topPicks: 'Top picks for you',
 recent: 'Recently played',
 mostPlayed: 'Most played',
 genres: 'Browse by genre',
 genresFailed: 'Couldn\'t load genres.',
 connect: 'Connect Apple Music to see your recommendations and library.',
 openSettings: 'Open Settings',
 loading: 'Loading Apple Music',
 allEmpty: 'No Apple Music recommendations yet.',
 shelfFailed: 'Couldn\'t load this shelf.',
 listFailed: t => 'Couldn\'t load ' + t + '.',
 offline: 'You\'re offline. Apple Music playback needs a connection.',
 forbidden: 'Apple Music refused this library read with the current sign in.',
 reconnect: 'Reconnect Apple Music in Settings.',
 retry: 'Retry',
 seeAll: 'See all',
 loadMore: 'Load more',
 loadingMore: 'Loading more…',
 cantPlay: 'This song can\'t play in Banana.',
 cantPlayShort: 'Can\'t play in Banana',
 nothingPlayable: t => 'Nothing in ' + t + ' can play in Banana.',
 empty: 'Nothing here yet.',
 addFolders: 'Add music folders',
 noLocal: 'No music from this PC yet.',
 addToQueue: 'Add to queue',
 savePlaylist: 'Save playlist',
 removeFromSidebar: 'Remove from sidebar',
 play: 'Play',
 playLoaded: 'Play',
 shuffleLoaded: 'Shuffle',
 shuffle: 'Shuffle',
 gone: 'This Apple Music page is no longer available.',
 itemGone: 'This Apple Music item is no longer available.',
 itemAmbiguous: 'This Apple Music item could not be matched after the list changed.'
};
/* Apple Music on Library and Liked songs. */
export const LIBRARY_LINES = {
 sources: {pc: 'On this PC', apple: 'Apple Music'},
 sections: {songs: 'Songs', albums: 'Albums', artists: 'Artists', playlists: 'Playlists'},
 filters: {all: 'All', pc: 'On this PC', apple: 'Apple Music'},
 sourceLabel: 'Library source',
 sectionLabel: 'Apple Music library',
 filterLabel: 'Liked songs source',
 provider: 'Apple Music',
 favorites: 'Apple Music Favorites',
 favoritesNote: 'Favorites',
 favoritesUnavailable: 'Apple Music favorites are unavailable in Banana.',
 favoritesEmpty: 'No Apple Music favorites yet.',
 favoritesFailed: 'Couldn\'t load Apple Music favorites.',
 emptySongs: 'No songs in your Apple Music library yet.',
 emptyAlbums: 'No albums in your Apple Music library yet.',
 emptyArtists: 'No artists in your Apple Music library yet.',
 emptyPlaylists: 'No Apple Music playlists yet.',
 libraryUnavailable: 'Your Apple Music library isn\'t available in Banana.',
 notConnected: 'Apple Music isn\'t connected.',
 openSettings: 'Open Settings',
 localEmpty: 'Songs you like on this PC show up here.',
 kindAlbum: 'Album',
 kindPlaylist: 'Playlist',
 kindCollection: 'Collection',
 play: 'Play',
 playLoaded: 'Play',
 shuffle: 'Shuffle',
 shuffleLoaded: 'Shuffle',
 playGroup: 'Play',
 shuffleGroup: 'Shuffle',
 moreOptions: t => 'More options for ' + t,
 addToQueue: 'Add to queue',
 groupSongs: n => n + (n === 1 ? ' song' : ' songs'),
 viewPlaylists: 'See all playlists',
 detailsLoading: 'Loading Apple Music',
 playlistSub: 'Apple Music'
};

/* Which failure codes get which line: offline and expired have their own, the rest are a scoped Retry. */
export const browseError = code => code === 'offline' ? 'offline' : code === 'expired' ? 'expired' : code === 'forbidden' ? 'forbidden' : 'failed';
/* What a scoped Retry line adds after "Couldn't load …": the closed host code says why, so a live report shows the real
   cause (a busy helper, no answer in time, or an answer Banana could not read) instead of one line for all of them. */
const BROWSE_WHY = {
 busy: 'Apple Music is busy. Try again in a moment.',
 timeout: 'Apple Music didn\'t answer in time.',
 malformed: 'Apple Music sent an answer Banana couldn\'t read.'
};
export const browseWhy = code => Object.prototype.hasOwnProperty.call(BROWSE_WHY, code) ? BROWSE_WHY[code] : '';

/* A calm message for a transport refusal that names Apple. bounds and notAllowed are shared with every other request, so the
   page leaves them on its normal error path. */
export const ERROR_TOASTS = {
 appleUnavailable: 'Apple Music isn\'t available right now.',
 appleBusy: 'Apple Music is busy. Try again in a moment.'
};

/* Local-only controls: Apple Music plays through its own player, so these settings do not apply to its songs. */
export const LOCAL_ONLY_KEYS = ['gapless', 'crossfade', 'crossfadeSec', 'normalization', 'outputDevice', 'exclusive', 'sampleRate', 'bitDepth', 'resampler', 'eq', 'eqPreset'];
export const APPLE_LOCK_NOTE = 'Not used for Apple Music.';

/* The Settings card for one status: the line, an optional calm note, and at most two buttons.
   `ready.signIn` says whether the Sign in button may be pressed (a fresh click token, not used yet), `ready.sent` that the click
   was already sent, and `ready.busy` that a Retry or Sign out is already on its way. */
export function describeStatus(status, ready = {}) {
 const st = status.state;
 const reason = reasonLine(status.reason);
 const d = {line: STATE_LINES[st], note: '', actions: []};
 if (st === 'unavailable' && reason) {
  d.line = reason;
  if (TOKEN_RESTART_REASONS.includes(status.reason)) d.note = TOKEN_RESTART_NOTE;
 } else if (reason) d.note = reason + '.';
 if (st === 'notSetUp') d.note = d.note ? d.note + ' ' + SETUP_NOTE : SETUP_NOTE;
 if (st === 'cdmUnavailable' || st === 'unavailable') d.actions.push({act: 'appleRetry', label: 'Retry', primary: false, disabled: !!ready.busy});
 if (st === 'signedOut') {
  d.actions.push({act: 'appleSignIn', label: 'Sign in', primary: true, disabled: !ready.signIn});
  if (ready.sent) d.note = SIGNING_IN_NOTE;
 }
 if (st === 'connected') d.actions.push({act: 'appleSignOut', label: 'Sign out', primary: false, disabled: !!ready.busy});
 return d;
}
