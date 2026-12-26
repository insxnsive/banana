// A function of the page's origin. bridge.rs adds the call, with the origin of the system it is built for.
((origin) => {
    "use strict";

    if (location.origin !== origin) {
        return;
    }

    const ops = [
        "search", "lyricsSearch", "addSoundCloudLink", "soundCloudCover", "playNext", "playNextRun", "addToEnd", "insertBefore", "appendArtistTrack", "appendAutoplay", "playNow", "startCollection", "startList", "extendList", "resolveKeepQueue",
        "move", "moveTo", "remove", "removeMany", "clearQueue", "jump", "next", "previous", "togglePlay", "seekPreview",
        "seekCommit", "seekCancel", "setShuffle", "setRepeat", "undo", "retryEntry",
        "skipUnavailable", "setVolume", "signOut", "requestDiagnostics", "requestLibrary",
        "requestSettings", "requestPlaylistGenre", "setPlaylistGenre", "requestLyricsOffset", "setLyricsOffset", "setSetting", "saveListenerData", "setSound", "windowTheme", "windowMode", "watchLevels", "requestLyrics", "addFolder", "removeFolder", "rescan", "clearArtCache", "requestThemes", "openThemesFolder", "requestThemeGallery", "installTheme", "removeTheme",
        "appleSignIn", "appleSignOut", "appleRetry", "appleSearch", "appleArtist", "appleArtistPlay", "appleArtistMotion", "artistLook", "artistLookMotion", "appleMix", "appleStation", "appleFavorite", "appleLibraryWrite", "appleBrowse", "appleHiResArt", "appleArtDemand", "appleArtMiss",
        "providerSearch", "providerSearchCatalog", "providerLookup", "providerArtist", "providerCollection", "providerArtistTracks", "providerRelated", "providerLibrary", "providerHome", "setAddonEnabled", "installAddon", "uninstallAddon", "addonAccount", "openAddonSignIn", "checkAddonUpdates",
        "checkForUpdate", "dismissUpdate", "openReleasePage", "installUpdate",
        "soloistState", "soloistPick", "soloistKey", "soloistPair", "soloistCancel", "soloistRemove", "setUseSoloist", "soloistGuideClosed", "openSoloistPage"
    ];
    const emptyOps = new Set([
        "next", "previous", "togglePlay", "seekCancel", "signOut", "requestDiagnostics", "requestLibrary",
        "requestSettings", "addFolder", "rescan", "clearArtCache", "requestThemes", "openThemesFolder", "requestThemeGallery", "appleSignOut", "appleRetry", "checkAddonUpdates",
        "checkForUpdate", "dismissUpdate", "openReleasePage", "installUpdate",
        "soloistState", "soloistPick", "soloistPair", "soloistCancel", "soloistRemove", "soloistGuideClosed"
    ]);
    const listeners = new Set();
    let nextId = 1;

    Object.defineProperty(window, "__bananaReceive", {
        configurable: false,
        writable: false,
        value(message) {
            for (const { fn } of [...listeners]) {
                try {
                    fn(message);
                } catch {
                    // A listener failure should not interrupt the other listeners.
                }
            }
        }
    });

    const api = {};
    for (const op of ops) {
        api[op] = (payload = {}) => {
            if (emptyOps.has(op)) {
                payload = {};
            } else {
                if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
                    throw new TypeError("Banana IPC payload must be an object");
                }
                if (op === "playNow") {
                    payload = { ...payload, origin: "pick" };
                }
            }

            const id = nextId;
            nextId = id === 0xffffffff ? 1 : id + 1;
            window.ipc.postMessage(JSON.stringify({ v: 1, id, sender: "ui", op, payload }));
            return id;
        };
    }

    api.onMessage = (fn) => {
        if (typeof fn !== "function") {
            throw new TypeError("Banana IPC listener must be a function");
        }
        if (listeners.size >= 8) {
            throw new RangeError("Banana IPC supports up to 8 listeners");
        }
        const subscription = { fn };
        listeners.add(subscription);
        return () => {
            listeners.delete(subscription);
        };
    };

    Object.defineProperty(window, "banana", {
        configurable: false,
        writable: false,
        value: Object.freeze(api)
    });
})
