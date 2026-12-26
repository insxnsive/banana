// The Banana account in the page, only in builds with the `accounts` feature. It draws the Banana account's card in
// Settings > Accounts, tells the host about likes and unlikes made in Banana, puts likes from the website in Banana's
// own lists, and shows Friends. It never sends a like to Apple Music, Spotify or SoundCloud: a like from the website
// goes through setLiked or the Apple like list directly, never through the click that also asks Apple.
(() => {
    "use strict";
    if (window.__bananaAccount) return;

    let status = { available: false, state: "signedOut" };
    let mods = null;
    let nextId = 0x50000000;
    // The like lists as last seen: key -> what the site may hear of the song (null until the library has it).
    let snap = null;
    // The lists as the page started, until the first look: a like made before that is a change too. They go once the host
    // says that nobody is signed in or Sync is off, as such likes are not for the website.
    let atStart = null;
    let heard = false;
    const syncing = () => status.state === "signedIn" && !!status.sync;
    const applied = new Set();

    const load = () => mods || (mods = Promise.all([
        import("/js/state.js"), import("/js/actions.js"),
    ]).then(([state, actions]) => {
        const m = { state, actions };
        if (!heard || syncing()) atStart = likesNow(m);
        // Before each save of the lists, so Banana can end or crash right after a like.
        state.beforeWrite?.add(() => look(m));
        return m;
    }));

    function send(payload) {
        const id = nextId;
        nextId = nextId >= 0x5fffffff ? 0x50000000 : nextId + 1;
        window.ipc.postMessage(JSON.stringify({ v: 1, id, sender: "ui", op: "account", payload }));
    }

    const text = (v) => (typeof v === "string" ? v : "");
    const ms = (v) => (Number.isFinite(v) && v > 0 ? Math.min(Math.round(v), 86400000) : null);
    const at = (v) => (Number.isFinite(v) && v > 0 ? Math.round(v) : null);

    // What the site may hear of a song from the library: title, artist, album, length, and a service's public id.
    function describe(s, st) {
        if (!s || !text(s.title) || !text(st.artistName(s))) return null;
        const id = s.identity || {};
        let source = "pc", ref;
        if (id.catalog !== undefined) { source = "apple"; ref = String(id.catalog); }
        // A song uploaded to your own Apple Music library may be titled after its file: it never goes.
        else if (id.libraryUpload !== undefined) return null;
        else if (id.soundcloud !== undefined || id.soundCloud !== undefined) { source = "soundcloud"; ref = String(id.soundcloud ?? id.soundCloud); }
        else if (id.spotify !== undefined) { source = "spotify"; ref = String(id.spotify).split(":").pop(); }
        else if (id.addon !== undefined) {
            if (id.addon?.source !== "spotify") return null;
            source = "spotify"; ref = String(id.addon.id).split(":").pop();
        } else if (id.local === undefined) return null;
        const out = { title: s.title, artist: st.artistName(s), album: text(st.albumTitle(s)), lengthMs: ms(s.durationMs), source };
        if (ref) out.ref = ref;
        // The host checks a PC song's title against its file by this id, and sends neither the id nor a title that
        // came from the file name.
        if (source === "pc" && id.local !== undefined) out.local = String(id.local);
        return out;
    }

    function likesNow(m) {
        const { store, Lib } = m.state;
        const out = new Map();
        for (const id of store.likes) out.set("p:" + id, describe(Lib.songs.get(id), m.state));
        for (const [cat, r] of Object.entries(store.appleLikes)) {
            out.set("a:" + cat, r && text(r.title) && text(r.artist) ? { title: r.title, artist: r.artist, album: text(r.album), lengthMs: ms(r.durationMs), source: "apple", ref: cat, at: at(r.likedAt) } : null);
        }
        for (const [link, r] of Object.entries(store.scLikes)) {
            out.set("s:" + link, r && text(r.title) && text(r.artist) ? { title: r.title, artist: r.artist, album: "", lengthMs: ms(r.durationMs), source: "soundcloud", ref: link, at: at(r.likedAt) } : null);
        }
        return out;
    }

    // At most 50 to a message, and fewer when their names are long, so a message stays small enough for the app to take.
    function parts(changes) {
        const out = [];
        let part = [], size = 0;
        for (const change of changes) {
            const long = JSON.stringify(change).length;
            if (part.length === 50 || (part.length && size + long > 20000)) { out.push(part); part = []; size = 0; }
            part.push(change);
            size += long;
        }
        if (part.length) out.push(part);
        return out;
    }
    function sendChanges(changes) {
        for (const part of parts(changes)) send({ do: "likes", changes: part });
    }

    // The likes from before. The app takes 240 messages at once and then 120 a second, and drops the rest without a word,
    // so they go 50 messages at a time. The answer goes last: should Banana end on the way, the question comes again.
    let adding = false;
    async function addOld(changes) {
        const list = parts(changes);
        const last = list.pop() || [];
        for (let i = 0; i < list.length; i++) {
            if (i && i % 50 === 0) await new Promise((r) => setTimeout(r, 500));
            send({ do: "oldPart", changes: list[i] });
        }
        send({ do: "old", on: true, changes: last });
    }

    // The Apple Music and SoundCloud like lists keep their newest likes only: a full list drops its oldest one by
    // itself. Such a drop is not the listener's unlike, so it must not reach the website.
    function trimmed(key, song, now, cap) {
        const kind = key.slice(0, 2);
        if (kind !== "a:" && kind !== "s:") return false;
        let count = 0, oldest = Infinity;
        for (const [k, s] of now) {
            if (!k.startsWith(kind)) continue;
            count += 1;
            if (s && s.at && s.at < oldest) oldest = s.at;
        }
        return count >= cap && (!song.at || song.at <= oldest);
    }

    // Likes and unlikes made in Banana since the last look. Only keys that come and go count, so a library that
    // finishes loading sends nothing.
    async function watchLikes() {
        const m = await load().catch(() => null);
        if (m) look(m);
    }
    function look(m) {
        if (!syncing()) { snap = null; return; }
        const now = likesNow(m);
        if (!snap) { snap = atStart || now; atStart = null; }
        const cap = Number(m.state.APPLE_LIKES_MAX) || 500;
        const changes = [];
        for (const [key, song] of now) if (!snap.has(key) && song) changes.push({ ...song, liked: true, at: song.at || Date.now() });
        for (const [key, last] of snap) {
            if (now.has(key)) continue;
            // Last seen before the library had the song.
            const song = last || (key.startsWith("p:") ? describe(m.state.Lib.songs.get(key.slice(2)), m.state) : null);
            if (song && !trimmed(key, song, now, cap)) changes.push({ ...song, liked: false, at: Date.now() });
        }
        const before = snap;
        snap = new Map([...now].map(([key, song]) => [key, song ?? before.get(key) ?? null]));
        if (changes.length) sendChanges(changes);
    }

    const fold = (t) => String(t || "").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
    const firstArtist = (a) => fold(String(a || "").split(/,|&|;| feat| ft\./i)[0]);

    // One look-up of the PC's songs by title and first artist, built once for each batch.
    function pcIndex(state) {
        const index = new Map();
        for (const x of state.Lib.songs.values()) {
            if (!x.identity || x.identity.local === undefined) continue;
            const k = fold(x.title) + "\u001f" + firstArtist(state.artistName(x));
            const list = index.get(k);
            if (list) list.push(x); else index.set(k, [x]);
        }
        return index;
    }

    // The streamed list a like belongs in: Apple Music by catalog id, SoundCloud by link.
    function putInList(state, list, key, like, s) {
        const has = !!list[key];
        if (like.liked && !has) {
            const rec = { title: s.title, artist: s.artist, durationMs: s.lengthMs || 0, likedAt: state.nextAppleLikeAt(list) };
            list[key] = list === state.store.appleLikes ? { catalog: key, album: text(s.album), ...rec } : rec;
            state.trimAppleLikes(list);
        } else if (!like.liked && has) delete list[key];
        else return;
        if (list === state.store.appleLikes) state.ensureAppleLikeSongs(); else state.ensureScLikeSongs();
        state.save();
    }

    // A like from the website goes in Banana's own lists, and nowhere else. Every like handed over is answered: put in
    // place, or with no place on this PC, so none waits in the host for good.
    async function applyIncoming(list) {
        if (!list.length) return;
        const m = await load().catch(() => null);
        if (!m || !m.state.Lib.data) return;
        const { state, actions } = m;
        const done = [];
        let index = null;
        for (const like of list) {
            const seen = like.songId + ":" + !!like.liked;
            if (applied.has(seen)) continue;
            const s = like.song || {};
            const own = typeof like.key === "string" ? like.key : "";
            let key = null;
            if (own.startsWith("soundcloud:")) {
                const link = own.slice("soundcloud:".length);
                putInList(state, state.store.scLikes, link, like, s);
                key = "s:" + link;
            } else if (s.source === "apple" && s.ref) {
                putInList(state, state.store.appleLikes, s.ref, like, s);
                actions.drawHearts(s.ref);
                key = "a:" + s.ref;
            } else if (own.startsWith("spotify:")) {
                const id = own.slice("spotify:".length);
                const found = [...state.store.likes].map((x) => state.Lib.songs.get(x)).find((x) => x && x.identity && x.identity.addon
                    && x.identity.addon.source === "spotify" && String(x.identity.addon.id).split(":").pop() === id);
                if (found && !like.liked) { actions.setLiked(found.id, false); key = "p:" + found.id; }
            } else {
                index = index || pcIndex(state);
                const found = (index.get(fold(s.title) + "\u001f" + firstArtist(s.artist)) || [])
                    .find((x) => !s.lengthMs || !x.durationMs || Math.abs(x.durationMs - s.lengthMs) <= 3000);
                if (found) { actions.setLiked(found.id, !!like.liked); key = "p:" + found.id; }
            }
            const known = snap || atStart;
            if (key && known) { if (like.liked) known.set(key, describe(state.Lib.songs.get(key.slice(2)), state) || known.get(key) || null); else known.delete(key); }
            applied.add(seen);
            done.push(like.songId);
        }
        if (done.length) send({ do: "applied", ids: done });
    }

    // ---------- Settings > Accounts ----------
    const css = `
.acct-banana+.kcard{margin-top:14px}
.acct-banana .ktile.who{border-radius:18px;font:600 15px/1 var(--ui)}
.acct-banana .ktile.who:not(.no){color:#1A1505}
.acct-banana .keep{flex:none;height:36px;padding:0 18px;border-radius:18px;font-size:14px;background:var(--accent);border-color:var(--accent);color:var(--on-accent,#1A1505)}
.acct-banana .keep[disabled]{opacity:.5}
:is(.acct-banana,.frview) .c1{background:#EA6C86}:is(.acct-banana,.frview) .c2{background:#7C93EE}:is(.acct-banana,.frview) .c3{background:#58B59F}:is(.acct-banana,.frview) .c4{background:#F0903F}
:is(.acct-banana,.frview) .c5{background:#C88BD6}:is(.acct-banana,.frview) .c6{background:#5BAFD3}:is(.acct-banana,.frview) .c7{background:#FFD23F}:is(.acct-banana,.frview) .c8{background:#EE5A4F}
#acctLeave:focus{outline:none}
body:has(#acctLeave:not([data-keep="tooOld"])) #updateNotice{display:none}
body:has(#updateNotice:not([hidden])) #acctLeave[data-keep="tooOld"]{bottom:calc(anchor(--update top) + 12px)}
`;
    function el(tag, cls, t) { const n = document.createElement(tag); if (cls) n.className = cls; if (t !== undefined) n.textContent = t; return n; }
    function btn(label, what, primary) { const b = el("button", "btn ghost acctbtn" + (primary ? " primary" : ""), label); b.type = "button"; b.dataset.acct = what; return b; }
    // Somebody asked the website to delete this account. The same words as on the website.
    // With Sync off Banana doesn't ask the website again. Once the day is over the card goes, but Settings says that Banana
    // can't know: the website may have started the days again.
    const over = (d) => !status.sync && !d.keep && d.from > 0 && d.from < Date.now();
    const leaving = () => (status.state === "signedIn" && status.deletion && typeof status.deletion === "object" ? status.deletion : null);
    const leavesOn = (d) => (Number.isFinite(d.from) && d.from > 0 ? "on " + new Date(d.from).toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric" }) : "soon");
    const leaveText = (d) => (over(d) ? "That day has passed. With Sync off, Banana can't check whether your account is still waiting to be deleted. Look at bananatunes.com, or press \"Keep my account\"." : {
        sending: "Telling the website that you want to keep it...",
        waiting: "Couldn't tell the website yet, so your account isn't safe. Banana keeps trying. Press again to try now.",
        tooOld: "This Banana is too old to tell the website, so your account isn't safe. Update Banana, or sign in at bananatunes.com and press \"Keep my account\" there before that day.",
        refused: "The website didn't accept that from here. Sign in at bananatunes.com and press \"Keep my account\" there before that day.",
    }[d.keep] || "Someone asked us to by email. If that wasn't you, or you changed your mind, press \"Keep my account\" before that day.");
    const keepBtn = (d) => { const b = btn("Keep my account", "keep", true); b.disabled = d.keep === "sending"; return b; };
    // The card over every page. "Not now" puts it away for the day; Settings > Accounts goes on saying it. It comes back
    // sooner when Banana can't tell the website after all, and after a new press on "Keep my account".
    const card = { hidden: "", drawn: "", keeping: false };
    const today = (d) => new Date().toDateString() + (d && ["tooOld", "refused"].includes(d.keep) ? d.keep : "");
    function drawLeaving() {
        const d = leaving();
        if (card.keeping && !d && status.state === "signedIn") import("/js/ui/toast.js").then((m) => m.toast("Your account stays")).catch(() => {});
        if (!d && status.state === "signedIn") card.hidden = "";
        card.keeping = !!d && ["sending", "waiting", "tooOld"].includes(d.keep);
        const draw = d && !over(d) && card.hidden !== today(d) ? JSON.stringify(d) : "";
        if (draw === card.drawn) return;
        card.drawn = draw;
        const old = document.querySelector("#acctLeave");
        if (!draw) { old?.remove(); return; }
        const box = el("div", "updnote");
        box.id = "acctLeave";
        box.dataset.keep = d.keep || "";
        box.setAttribute("role", "status");
        box.setAttribute("aria-labelledby", "acctLeaveT");
        const title = el("p", "updtitle", "Your Banana account will be deleted " + leavesOn(d));
        title.id = "acctLeaveT";
        const acts = el("div", "updacts");
        const later = btn("Not now", "notNow");
        const keep = keepBtn(d);
        keep.className = "btn primary";
        later.className = "btn ghost";
        acts.append(later, keep);
        box.append(title, el("p", "updtext", leaveText(d)), acts);
        const focused = old && old.contains(document.activeElement) ? document.activeElement : null;
        // After the update notice and before the message, which stands on top of it in a small window (artist.css).
        const update = document.querySelector("#updateNotice");
        if (old) old.replaceWith(box); else if (update) update.after(box); else document.body.append(box);
        if (focused) { box.tabIndex = -1; (focused.dataset.acct === "notNow" ? later : keep.disabled ? box : keep).focus({ preventScroll: true }); }
    }
    const plays = (n) => n + (n === 1 ? " play" : " plays");
    function syncLine() {
        if (!status.sync) return "";
        if (status.historyPaused) return "History is paused on the website";
        const lines = [];
        if (status.problem === "offline") lines.push("Couldn't reach the website. Trying again soon");
        else if (status.waitingPlays > 0) lines.push("Waiting to send " + plays(status.waitingPlays));
        if (status.droppedPlays > 0) lines.push(plays(status.droppedPlays) + " couldn't be kept");
        return lines.join(". ");
    }
    const PROBLEMS = { signInFailed: "Couldn't sign in. Try again.", signedOutOnSite: "Signed out on the website.", tooOld: "Update Banana to use your account." };
    // The card, from the parts Settings draws all its rows with (ui/js/views/settingsKit.js). Each press carries data-acct.
    function accountCard(k) {
        if (!status.available || !k) return "";
        const press = (what, name, icon, o = {}) => k.btnHtml("acct-" + what, name, icon, { ...o, data: { acct: what } });
        const SENDS = "Banana sends the songs you play and like.";
        const rows = [];
        if (status.state === "signedIn") {
            const name = text(status.name) || "Banana account";
            rows.push(k.row({ k: "acct-main", tile: true, name, line: status.handle ? "@" + status.handle : "",
                leadHtml: '<span class="ktile who ' + colour(status.handle || name) + '" aria-hidden="true">' + k.esc(Array.from(name.trim())[0] || "?") + "</span>",
                control: k.askHtml("acct-signOut", "Sign out of Banana", "Sign out", "log-out", { acct: "signOut" }) }));
            const d = leaving();
            if (d) rows.push(k.row({ k: "acct-leave", cls: "tiled", lead: "triangle-alert", status: true, name: (over(d) ? "Your account was to be deleted " : "Your account will be deleted ") + leavesOn(d), line: leaveText(d),
                control: '<button type="button" class="btn keep" data-act="acct-keep" data-acct="keep"' + (d.keep === "sending" ? " disabled" : "") + ">Keep my account</button>" }));
            rows.push(k.row({ k: "acct-sync", cls: "tiled", lead: "cloud", name: "Sync", marks: [{ kind: "send", text: SENDS }], line: syncLine(), status: true,
                control: k.switchHtml("acct-sync", { act: "acct-sync", data: { acct: "sync" }, on: !!status.sync, desc: true }) }));
            if (status.askOld) rows.push(k.row({ k: "acct-old", cls: "tiled", lead: "heart", name: "Also add the songs you already like?", line: "Sends title, artist, album, length, like date and a streamed song's link.",
                control: press("notOld", "Not now", "x") + press("addOld", "Add them", "check", { kind: "yes" }) }));
        } else {
            const waiting = status.state === "waiting";
            rows.push(k.row({ k: "acct-main", tile: true, name: "Banana account", status: true,
                // Only test builds against a server on this PC send it: they open no browser, the test does.
                attrs: waiting && typeof status.connectUrl === "string" ? ' data-connect-url="' + k.esc(status.connectUrl) + '"' : "",
                leadHtml: k.tileHtml("Banana account", k.ic("artist"), { plain: true, cls: "who" }),
                marks: [{ kind: "send", text: "See your plays and likes on the Banana website. " + SENDS }],
                line: waiting ? "Finish in your browser." : PROBLEMS[status.problem] || "",
                control: waiting ? press("cancel", "Cancel", "x") : press("signIn", "Sign in", "log-in", { kind: "yes" }) }));
        }
        return '<div class="acct-banana">' + k.card("Banana account", rows) + "</div>";
    }
    // Settings draws the card with the rest of its window. It is drawn again only when something in the card changed.
    let cardKey = "";
    function drawGroup() {
        const key = JSON.stringify([status.available, status.state, status.name, status.handle, status.sync, status.askOld, status.problem, status.deletion, status.connectUrl, syncLine()]);
        const tab = document.querySelector("#tab-accounts");
        if (key === cardKey && document.querySelector("#settings .acct-banana")) return;
        cardKey = key;
        if (!document.querySelector("#settings")?.open || tab?.getAttribute("aria-selected") !== "true") return;
        import("/js/views/settings.js").then((m) => m.refreshSettings()).catch(() => {});
    }
    async function onClick(event) {
        const b = event.target.closest && event.target.closest("[data-acct]");
        if (!b || !b.closest(".acct-banana,#acctLeave")) return;
        // A press on the word of a question goes on to Settings, which closes the question.
        if (!b.closest(".kask")) event.stopPropagation();
        const what = b.dataset.acct;
        if (what === "signIn" || what === "cancel" || what === "signOut") send({ do: what });
        else if (what === "keep") { card.hidden = ""; send({ do: "keep" }); drawLeaving(); }
        else if (what === "notNow") { card.hidden = today(leaving()); drawLeaving(); }
        else if (what === "sync") send({ do: "sync", on: b.getAttribute("aria-checked") !== "true" });
        else if (what === "notOld" && !adding) send({ do: "old", on: false });
        else if (what === "addOld" && !adding) {
            adding = true;
            try {
                const m = await load().catch(() => null);
                const all = m ? [...likesNow(m).values()].filter(Boolean).map((s) => ({ ...s, liked: true, at: s.at || Date.now() })) : [];
                await addOld(all);
            } finally {
                adding = false;
            }
        }
    }

    // ---------- Friends ----------
    // The Friends button and its view. Signed out it offers the sign-in, and with Sync off it offers to turn Sync on.
    // The view takes the right panel under its header, or the Full screen drawer in small windows. Names and songs come from
    // the website and are drawn as text only. No address from the website is opened or loaded here: the host fetches the
    // pictures and gives a local path.
    const FRIENDS_CSS = `
#frBtn{position:relative}
.nphead:has(#frBtn) h2{font-size:13px}
.nphead .nphbtns:has(#frBtn){gap:0}
#frBtn .mk{position:absolute;top:3px;right:3px;width:7px;height:7px;border-radius:50%;background:var(--accent);box-shadow:0 0 0 2px var(--np-bg);transform:scale(0);transition:transform .26s cubic-bezier(.2,1.6,.4,1)}
#frBtn.req .mk{transform:scale(1)}
#frBtn.ctl .mk{top:6px;right:6px;box-shadow:0 0 0 2px var(--bar-bg)}
@media (max-width:1440px){#bar .right:has(#frBtn){gap:4px}}
@media (max-width:960px){#bar .right:has(#frBtn) .vol{width:72px}}
.frv>:not(.nphead):not(.fs-qhead):not(.frview){display:none!important}
.frview{flex:1;min-height:0;display:flex;flex-direction:column}
.fs-queue .frview{padding:0 4px 16px}
.frview .frtop{flex:none;display:flex;gap:8px;padding:0 0 16px;margin:0}
.frview .frtop[hidden]{display:none}
.frview .frtop input{flex:1;min-width:0;height:36px;padding:0 14px;border-radius:18px;border:1px solid var(--b3);background:transparent;color:var(--text);font:400 14px/1 var(--ui)}
.frview .frtop input:focus-visible{outline:2px solid var(--accent);outline-offset:1px}
.frview .frbody{flex:1;min-height:0;display:flex;flex-direction:column}
.frview .frscroll{flex:1;min-height:0;overflow-y:auto;margin:0 -12px 0 -10px;padding-right:8px;display:flex;flex-direction:column;gap:4px}
.frview .frscroll::-webkit-scrollbar{width:4px}
.frview .frscroll::-webkit-scrollbar-thumb{background:var(--b3);border-radius:4px}
.frview .frrow{display:flex;align-items:center;gap:12px;padding:10px;border-radius:12px;width:100%}
.frview .frrow:hover{background:var(--row-hover)}
.frview .pic{flex:none;display:grid;place-items:center;width:40px;height:40px;border-radius:50%;font:600 16px/1 var(--ui);color:#1A1505}
.frview .tx{flex:1;min-width:0;display:flex;flex-direction:column;align-items:flex-start;gap:2px}
.frview .tx>button{max-width:100%;text-align:left}
.frview .nm{font:600 14px/18px var(--ui);color:var(--text)}
.frview .nm:hover{text-decoration:underline}
.frview .sg{display:flex;flex-direction:column;align-items:flex-start;gap:2px;max-width:100%}
.frview .sgt{display:flex;align-items:center;gap:6px;max-width:100%;font:500 13px/18px var(--ui);color:var(--text)}
.frview .ar{max-width:100%;font:400 12px/16px var(--ui);color:var(--text2)}
.frview .eq{flex:none;display:inline-flex;align-items:flex-end;gap:2px;height:10px}
.frview .eq i{width:2px;height:10px;border-radius:1px;background:var(--accent-text);transform-origin:bottom}
/* Each part of a loop has one step for each 30th of a second it lasts, so the bars of all friends move in the same 30 frames a
second. Without steps the screen shows every frame it can for them. Under the full screen view they rest. */
.frview .eq i:nth-child(1){transform:scaleY(.6);animation:frEq1 1.1s infinite}
.frview .eq i:nth-child(2){transform:scaleY(1);animation:frEq2 .9s infinite}
.frview .eq i:nth-child(3){transform:scaleY(.4);animation:frEq3 1.3s infinite}
@keyframes frEq1{0%,100%{transform:scaleY(.6);animation-timing-function:steps(12)}36.364%{transform:scaleY(1);animation-timing-function:steps(11)}69.697%{transform:scaleY(.3);animation-timing-function:steps(10)}}
@keyframes frEq2{0%,100%{transform:scaleY(1);animation-timing-function:steps(8)}29.63%{transform:scaleY(.4);animation-timing-function:steps(10)}66.667%{transform:scaleY(.8);animation-timing-function:steps(9)}}
@keyframes frEq3{0%,100%{transform:scaleY(.4);animation-timing-function:steps(16)}41.026%{transform:scaleY(.9);animation-timing-function:steps(7)}58.974%{transform:scaleY(.5);animation-timing-function:steps(8)}79.487%{transform:scaleY(1);animation-timing-function:steps(8)}}
[inert] .frview .eq i{animation-play-state:paused}
:root.reduce-motion .frview .eq i{animation:none}
.frview .cv{flex:none;width:44px;height:44px;border-radius:7px;overflow:hidden}
.frview .cv .art,.frview .cv img{width:44px;height:44px;border-radius:7px}
.frview .frnote{margin:auto 0;padding:0 12px 40px;text-align:center;color:var(--text2);font-size:14px;line-height:20px}
.frview .frnote b{display:block;margin-bottom:6px;font:600 16px/22px var(--ui);color:var(--text)}
.frview .frask{margin:auto 0;padding:0 12px 40px;display:flex;flex-direction:column;align-items:center;gap:10px}
.frview .frask .frnote{margin:0;padding:0;text-wrap:balance}
.frview .frreq{flex:none;display:flex;flex-direction:column;gap:12px;padding:14px;margin-bottom:12px;border-radius:14px;background:var(--hover2)}
.frview .frreq .who{display:flex;align-items:center;gap:12px}
.frview .frreq .acts{display:flex;flex-direction:column;gap:8px}
.frview .frbtn{flex:none;display:grid;place-items:center;white-space:nowrap;height:34px;padding:0 14px;border-radius:17px;font:600 13px/1 var(--ui);border:1px solid var(--b3);color:var(--text);text-align:center}
.frview .frreq .frbtn{width:100%}
.frview .frbtn.primary{background:var(--accent);border-color:var(--accent);color:var(--on-accent,#1A1505)}
.frview .frtop .frbtn{height:36px}
.frview .pic{position:relative}
.frview .pic.on::after{content:"";position:absolute;right:-1px;bottom:-1px;width:12px;height:12px;border-radius:50%;background:#4CC38A;box-shadow:0 0 0 2px var(--s2)}
.frview .frrow.off .pic{opacity:.55}
.has-pic>svg,.has-pic>img{display:block;width:100%;height:100%;border-radius:inherit;object-fit:cover}
`;
    const FRIEND_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 20v-1.5a3.5 3.5 0 0 0-3.5-3.5h-6A3.5 3.5 0 0 0 3 18.5V20"/><circle cx="9.5" cy="8" r="3.5"/><path d="M21 20v-1.5a3.5 3.5 0 0 0-2.6-3.4"/><path d="M15.5 4.6a3.5 3.5 0 0 1 0 6.8"/></svg>';
    const NOTES = {
        sent: () => "Request sent",
        noOne: () => "No one with that username",
        newFriend: (name) => name + " is now your friend",
        blocked: (name) => name + " blocked. You can undo it in Settings on the website.",
        notBlocked: (name) => "Couldn't block " + name + ". Try again.",
        slowDown: () => "Too many requests. Try again later.",
        newAccount: () => "New accounts can send requests after 3 days.",
        tooManyFriends: () => "You already have 200 friends, the most there can be.",
        failed: () => "Couldn't reach the website. Try again.",
    };
    const fr = { on: false, where: null, back: null, sentOpen: false, note: null, drawn: "", rows: [], button: null, focused: false, view: null, action: false };
    let frMods = null;
    const frLoad = () => frMods || (frMods = Promise.all([
        import("/js/state.js"), import("/js/ui/toast.js"), import("/js/views/settings.js"), import("/js/player/nowplaying.js"),
        import("/js/player/fullscreen.js"), import("/js/ui/menu.js"), import("/js/host/commands.js"), import("/js/player/cover.js"),
        import("/js/ui/icons.js"),
    ]).then(([state, toast, settings, np, fs, menu, commands, cover, icons]) => ({ state, toast, settings, np, fs, menu, commands, cover, icons })));
    const friendsData = () => (status.state === "signedIn" && status.sync && status.friends && typeof status.friends === "object" ? status.friends : null);
    // Signed out, waiting for the browser, or Sync off: the view says so and has the one button that helps.
    const friendsAsk = () => (friendsData() ? null : status.state === "waiting" ? ["Finish in your browser", "", "cancel", "Cancel"]
        : status.state === "signedIn" ? ["Friends needs Sync", "", "syncOn", "Turn on Sync"]
            : ["You're not signed in to a Banana account", PROBLEMS[status.problem] || "", "signIn", "Sign in"]);
    // Mash: who is online, and the invites that came. Only in builds that have Mash, while signed in with Sync on.
    const mashData = () => (friendsData() && status.mash && typeof status.mash === "object" ? status.mash : null);
    const onlineSet = () => new Set((Array.isArray(mashData()?.online) ? mashData().online : []).filter((h) => typeof h === "string"));
    // For the Mash pop-up: friends online with their names, by name; who is invited; the invites that came.
    function mashDetail() {
        const mash = mashData();
        if (!mash) return null;
        const data = friendsData();
        const names = new Map([...(Array.isArray(data.all) ? data.all : []), ...(Array.isArray(data.list) ? data.list : [])]
            .filter((f) => f && typeof f.handle === "string" && typeof f.name === "string").map((f) => [f.handle, f]));
        const online = [...onlineSet()].map((handle) => ({ handle, name: names.get(handle)?.name || handle, pic: names.get(handle)?.pic }))
            .sort((a, b) => a.name.localeCompare(b.name));
        const invited = (Array.isArray(mash.invited) ? mash.invited : []).filter((h) => typeof h === "string");
        const invites = (Array.isArray(mash.invites) ? mash.invites : [])
            .filter((i) => i && typeof i.id === "string" && typeof i.handle === "string" && typeof i.name === "string");
        return { online, invited, invites, loaded: !!data.loaded };
    }
    const visibleRequests = () => (Array.isArray(friendsData()?.incoming) ? friendsData().incoming : []);
    const NARROW = "(max-width:1180px)";
    const narrow = () => typeof matchMedia === "function" && matchMedia(NARROW).matches;
    const colour = (handle) => { let h = 0; for (const c of String(handle)) h = (h * 31 + c.charCodeAt(0)) >>> 0; return "c" + (h % 8 + 1); };
    const initial = (name) => (Array.from(String(name).trim())[0] || "?").toUpperCase();
    // The six faces a person can pick on the website, drawn as there (its web/js/drawn.js).
    const FACES = [
        ["#FFD23F", "#2A2418", "#F3D9B8", '<path d="M29 42a21 21 0 0 1 42 0" fill="none" stroke="#2A2418" stroke-width="5"/><rect x="25" y="38" width="9" height="16" rx="4.5" fill="#C8402F"/><rect x="66" y="38" width="9" height="16" rx="4.5" fill="#C8402F"/>'],
        ["#C88BD6", "#4B2A66", "#F6D9C6", '<path d="M30 70V42a20 20 0 0 1 40 0v28h-8V46q-12 2-19-8-2 7-5 9v23z" fill="#2B1838"/>'],
        ["#58B59F", "#F2C14E", "#A96F48", '<circle cx="50" cy="18" r="9" fill="#2A1710"/><path d="M31 42a19 19 0 0 1 38 0q-19-14-38 0z" fill="#2A1710"/>'],
        ["#5BAFD3", "#123247", "#EBC6A4", '<path d="M31 38a19 19 0 0 1 38 0z" fill="#E4572E"/><rect x="28" y="34" width="44" height="8" rx="4" fill="#FFF0DC"/>'],
        ["#EA6C86", "#5B0F2A", "#C98C63", '<g fill="#3A1810"><circle cx="35" cy="32" r="10"/><circle cx="50" cy="25" r="12"/><circle cx="65" cy="32" r="10"/><circle cx="31" cy="45" r="7"/><circle cx="69" cy="45" r="7"/></g>'],
        ["#D9A34A", "#20211F", "#F0CFAE", '<path d="M31 38a19 19 0 0 1 38 0z" fill="#264653"/><path d="M50 32h30a3 3 0 0 1 0 7H50z" fill="#264653"/>'],
    ];
    const faceSvg = ([ground, body, skin, extra]) => '<svg viewBox="0 0 100 100" aria-hidden="true"><path d="M0 0h100v100H0z" fill="' + ground + '"/><path d="M12 104a38 34 0 0 1 76 0z" fill="' + body + '"/><path d="M42 54h16v16a8 8 0 0 1-16 0z" fill="' + skin + '"/><circle cx="50" cy="44" r="18" fill="' + skin + '"/>' + extra + "</svg>";
    // Puts a person's picture in `box`, which already has their colour and a round shape: the face they picked, the
    // picture the host fetched, or their initial. The Mash pop-up and cards use it too.
    function putPic(box, person) {
        const pic = text(person?.pic), face = /^face:([1-6])$/.exec(pic);
        const letter = () => { box.classList.remove("has-pic"); box.textContent = initial(person?.name || person?.handle || ""); };
        letter();
        if (face) {
            box.innerHTML = faceSvg(FACES[face[1] - 1]);
            box.classList.add("has-pic");
        } else if (/^\/art\/[0-9a-f]{32}\.jpg$/.test(pic)) {
            const img = document.createElement("img");
            img.alt = ""; img.draggable = false;
            img.addEventListener("error", letter, { once: true });
            img.src = pic;
            box.replaceChildren(img);
            box.classList.add("has-pic");
        }
    }

    function sendOpen() {
        // Without a list there is nothing to read. A sign-out ends it in the host too, so it is told again after a sign-in.
        const want = fr.on && !!friendsData() && document.visibilityState !== "hidden";
        if (want !== fr.sentOpen) { fr.sentOpen = want; send({ do: "friends", on: want }); }
    }
    // The window came to the front: someone may have accepted a request on the website meanwhile.
    const lookAgain = () => { if (fr.sentOpen) send({ do: "friends", on: true }); };

    function seatButton() {
        const head = document.querySelector("#np .nphead .nphbtns"), right = document.querySelector("#bar .right");
        if (!status.available) { fr.button?.remove(); return; }
        // Without the right panel (a small window, or hidden by the listener) the button is in the player bar.
        const bar = !!right && (narrow() || !!document.querySelector(".app.no-np"));
        if (!bar && !head) return;
        if (!fr.button) {
            const b = el("button");
            b.id = "frBtn";
            b.type = "button";
            b.title = "Friends";
            b.innerHTML = FRIEND_ICON + '<span class="mk"></span>';
            b.addEventListener("click", () => toggleFriends());
            // The header is drawn again on every change, which drops the focus: remember it was here.
            b.addEventListener("focus", () => { fr.focused = true; });
            b.addEventListener("blur", () => queueMicrotask(() => { if (b.isConnected && document.activeElement !== b) fr.focused = false; }));
            fr.button = b;
        }
        // First in the header's row, before Mini player. In the bar right after Mash, or before the volume without it.
        const lt = bar && right.querySelector("#ltBtn"), mute = bar && right.querySelector("#muteBtn");
        const there = bar ? (lt ? lt.nextSibling === fr.button : fr.button.parentNode === right && fr.button.nextSibling === mute) : head.firstChild === fr.button;
        if (!there) {
            fr.button.className = bar ? "ctl" : "iconbtn";
            if (lt) lt.after(fr.button); else if (bar) right.insertBefore(fr.button, mute); else head.prepend(fr.button);
            if (fr.focused && (!document.activeElement || document.activeElement === document.body)) fr.button.focus({ preventScroll: true });
        }
        const n = visibleRequests().length;
        fr.button.classList.toggle("req", n > 0);
        fr.button.setAttribute("aria-pressed", String(fr.on));
        fr.button.classList.toggle("on", fr.on);
        const label = n ? "Friends, " + n + (n === 1 ? " request" : " requests") : "Friends";
        if (fr.button.getAttribute("aria-label") !== label) fr.button.setAttribute("aria-label", label);
    }

    // Where the view sits now: the right panel, or the Full screen drawer.
    function frHost() {
        if (fr.where === "np") {
            const np = document.querySelector("#np");
            return np && { root: np, head: np.querySelector(".nphead"), title: np.querySelector(".nphead h2") };
        }
        const q = document.querySelector("#fsQueue");
        return q && { root: q, head: q.querySelector(".fs-qhead"), title: q.querySelector("#fsqh") };
    }

    // The panel and the drawer draw themselves again on every change: the view goes back in under the header each time.
    function placeView() {
        if (!fr.on) return;
        const h = frHost();
        if (!h || !h.head) return;
        if (!h.root.classList.contains("frv")) h.root.classList.add("frv");
        if (!fr.view) buildView();
        if (h.head.nextSibling !== fr.view) h.head.after(fr.view);
        if (h.title && h.title.textContent !== "Friends") h.title.textContent = "Friends";
        // The drawer shows Friends, not Up next: its button isn't lit meanwhile.
        const upNext = fr.where === "fs" && document.querySelector("#fsQueueBtn");
        if (upNext && upNext.getAttribute("aria-pressed") !== "false") upNext.setAttribute("aria-pressed", "false");
    }

    function unplace() {
        for (const root of document.querySelectorAll(".frv")) {
            root.classList.remove("frv");
            const t = root.querySelector(".nphead h2") || root.querySelector("#fsqh");
            if (t && t.textContent === "Friends") t.textContent = t.id === "fsqh" ? "Up next" : (document.querySelector("#np.lyrics-on") ? "Lyrics" : "Now playing");
        }
        fr.view?.remove();
        const upNext = document.querySelector("#fsQueueBtn"), drawer = document.querySelector("#fsQueue");
        if (upNext && drawer) upNext.setAttribute("aria-pressed", String(!drawer.hidden));
    }

    async function openFriends() {
        const m = await frLoad().catch(() => null);
        if (!m || !status.available || fr.on) return;
        if (m.fs.fsOpen() || narrow()) {
            fr.where = "fs";
            fr.back = { fs: m.fs.fsOpen(), q: m.fs.fsQueueOpen() };
            if (!fr.back.fs && !m.fs.openFullscreen({ from: fr.button })) return;
            fr.on = true;
            if (!m.fs.fsQueueOpen()) m.fs.toggleFsQueue(true);
        } else {
            fr.where = "np";
            fr.back = { hidden: m.state.store.settings.showNowPlaying === false };
            fr.on = true;
            if (fr.back.hidden) m.settings.setSetting("showNowPlaying", true);
        }
        placeView();
        drawView();
        seatButton();
        m.fs.updateNowPlayingActions?.();
        sendOpen();
    }

    // `restore` puts back what showed before Friends: a hidden panel hides again, a Full screen opened for Friends closes.
    async function closeFriends(restore) {
        if (!fr.on) return;
        const where = fr.where, back = fr.back;
        fr.on = false; fr.where = null; fr.back = null;
        unplace();
        seatButton();
        sendOpen();
        const m = await frLoad().catch(() => null);
        if (!m) return;
        m.fs.updateNowPlayingActions?.();
        if (!restore || !back) return;
        if (where === "np" && back.hidden) m.settings.setSetting("showNowPlaying", false);
        if (where === "fs") {
            if (!back.q && m.fs.fsQueueOpen()) m.fs.toggleFsQueue(false);
            if (!back.fs) m.fs.closeFullscreen();
        }
    }
    const toggleFriends = () => (fr.on ? closeFriends(true) : openFriends());

    function buildView() {
        const v = el("section", "frview");
        v.setAttribute("aria-label", "Friends");
        const form = el("form", "frtop");
        const input = el("input");
        input.type = "text";
        input.name = "handle";
        input.placeholder = "Username";
        input.maxLength = 32;
        input.autocomplete = "off";
        input.spellcheck = false;
        input.setAttribute("aria-label", "Add a friend by their Banana username");
        const add = el("button", "frbtn", "Add");
        add.type = "submit";
        form.append(input, add);
        form.addEventListener("submit", (event) => {
            event.preventDefault();
            const text = input.value.trim();
            if (!text) { input.focus(); return; }
            send({ do: "friendAdd", handle: text.slice(0, 64) });
            input.value = "";
        });
        const body = el("div", "frbody");
        v.append(form, body);
        v.addEventListener("click", onViewClick);
        v.addEventListener("contextmenu", onViewMenu);
        fr.view = v;
        fr.drawn = "";
    }

    let songIndex = null, songIndexSize = -1;
    // A friend's song on this PC, by title and first artist, for its cover and a click that plays it at once.
    function onThisPc(state, song) {
        if (!state.Lib.data) return null;
        if (!songIndex || songIndexSize !== state.Lib.songs.size) { songIndex = pcIndex(state); songIndexSize = state.Lib.songs.size; }
        return (songIndex.get(fold(song.title) + "\u001f" + firstArtist(song.artist)) || [])[0] || null;
    }

    function friendRow(f, i, m) {
        const song = f.song || {};
        const row = el("div", "frrow");
        row.setAttribute("role", "listitem");
        const line = f.song ? f.name + ", listening to " + song.title + " by " + song.artist : f.name;
        row.title = line;
        row.dataset.i = String(i);
        row.dataset.handle = f.handle;
        if (mashData()) row.classList.toggle("off", !f.online);
        const pic = el("button", "pic " + colour(f.handle) + (f.online ? " on" : ""));
        putPic(pic, f);
        pic.type = "button"; pic.tabIndex = -1; pic.dataset.fr = "profile";
        pic.setAttribute("aria-hidden", "true");
        const tx = el("div", "tx");
        const name = el("button", "nm ellipsis", f.name);
        name.type = "button"; name.dataset.fr = "profile";
        name.setAttribute("aria-label", "Open " + f.name + "'s profile");
        const state = mashData() ? el("span", "sr", f.online ? "Online" : "Offline") : null;
        if (!f.song) {
            tx.append(name, el("span", "ar ellipsis", "@" + f.handle));
            if (state) tx.append(state);
            row.append(pic, tx);
            return row;
        }
        const play = el("button", "sg");
        play.type = "button"; play.dataset.fr = "play";
        play.setAttribute("aria-label", line);
        const top = el("span", "sgt");
        const eq = el("span", "eq"); eq.append(el("i"), el("i"), el("i"));
        top.append(eq, el("span", "ellipsis", song.title));
        play.append(top, el("span", "ar ellipsis", song.artist));
        tx.append(name, play);
        if (state) tx.append(state);
        row.append(pic, tx);
        const here = m && onThisPc(m.state, song);
        if (here) {
            const cv = el("button", "cv");
            cv.type = "button"; cv.tabIndex = -1; cv.dataset.fr = "play";
            cv.setAttribute("aria-hidden", "true");
            // Banana's own cover of its own song, never a picture from the website.
            cv.innerHTML = m.cover.coverArt(here);
            row.append(cv);
        }
        return row;
    }

    function note(strong, line = "") {
        const p = el("p", "frnote");
        p.append(el("b", "", strong), document.createTextNode(line));
        return p;
    }

    async function drawView() {
        if (!fr.on || !fr.view) return;
        const m = await frLoad().catch(() => null);
        if (!fr.on || !fr.view) return;
        const ask = friendsAsk(), data = friendsData() || {};
        const list = Array.isArray(data.list) ? data.list : [];
        const req = visibleRequests()[0];
        const listening = new Set(list.map((f) => f.handle));
        const online = onlineSet();
        // Those listening first, then the others online, then those offline at the bottom, each by name.
        const others = (Array.isArray(data.all) ? data.all : []).filter((f) => !listening.has(f.handle))
            .map((f) => ({ ...f, online: online.has(f.handle) }))
            .sort((a, b) => (b.online - a.online) || a.name.localeCompare(b.name));
        const rows = [...list.map((f) => ({ ...f, online: true })), ...others];
        const key = JSON.stringify([ask, data.loaded, data.offline, data.count, rows, req, m && m.state.Lib.songs.size]);
        if (key === fr.drawn) return;
        fr.drawn = key;
        const body = fr.view.querySelector(".frbody");
        const parts = [];
        if (ask) {
            const [strong, line, what, label] = ask;
            const box = el("div", "frask");
            const b = el("button", "frbtn" + (what === "cancel" ? "" : " primary"), label);
            b.type = "button"; b.dataset.fr = what;
            box.append(note(strong, line), b);
            parts.push(box);
        }
        if (req) {
            const box = el("div", "frreq");
            const who = el("div", "who");
            const tx = el("span", "tx");
            tx.append(el("span", "nm", req.name), el("span", "ar", "wants to be friends"));
            const pic = el("span", "pic " + colour(req.handle));
            putPic(pic, req);
            who.append(pic, tx);
            const acts = el("div", "acts");
            const accept = el("button", "frbtn primary", "Accept on the site");
            accept.type = "button"; accept.dataset.fr = "accept";
            const later = el("button", "frbtn", "Not now");
            later.type = "button"; later.dataset.fr = "hide"; later.dataset.id = req.id;
            acts.append(accept, later);
            box.append(who, acts);
            parts.push(box);
        }
        fr.rows = rows;
        if (ask) {
            // Nothing else to show.
        } else if (rows.length) {
            const scroll = el("div", "frscroll");
            scroll.setAttribute("role", "list");
            scroll.setAttribute("aria-label", "Friends");
            rows.forEach((f, i) => scroll.append(friendRow(f, i, m)));
            parts.push(scroll);
        } else if (data.offline) {
            parts.push(note("Couldn't reach the website"));
        } else if (data.loaded && data.count === 0) {
            parts.push(note("No friends yet", "Add someone by their Banana username to see what they're listening to."));
        }
        const keep = body.querySelector(".frscroll")?.scrollTop || 0;
        // A keyboard user keeps their place: the same button of the same friend gets the focus back, else the field.
        const active = document.activeElement;
        const had = active && body.contains(active) ? { fr: active.dataset.fr, handle: active.closest(".frrow")?.dataset.handle } : null;
        const form = fr.view.querySelector(".frtop");
        form.hidden = !!ask;
        body.replaceChildren(...parts);
        const scroll = body.querySelector(".frscroll");
        if (scroll) scroll.scrollTop = keep;
        if (had) {
            const again = [...body.querySelectorAll("[data-fr]")].find((b) => b.dataset.fr === had.fr && b.tabIndex !== -1
                && (b.closest(".frrow")?.dataset.handle) === had.handle);
            (again || (ask ? body.querySelector(".frbtn") : form.querySelector("input")))?.focus({ preventScroll: true });
        }
    }

    function friendAt(target) {
        const row = target.closest && target.closest(".frrow");
        return row ? fr.rows[Number(row.dataset.i)] || null : null;
    }

    // A song is played from this PC when it is here, and otherwise looked up with Banana's own search by its title and
    // artist. The website's id is not used until Banana can check it.
    async function playFriendSong(f) {
        const m = await frLoad().catch(() => null);
        if (!m) return;
        const here = onThisPc(m.state, f.song);
        if (here) { m.commands.A.playSong(here.id); return; }
        const q = document.querySelector("#q");
        if (!q) return;
        q.value = (f.song.title + " " + f.song.artist).slice(0, 200);
        q.dispatchEvent(new Event("input", { bubbles: true }));
    }

    function onViewClick(event) {
        const b = event.target.closest && event.target.closest("[data-fr]");
        if (!b) return;
        const what = b.dataset.fr;
        if (what === "accept") send({ do: "open" });
        else if (what === "signIn" || what === "cancel") send({ do: what });
        else if (what === "syncOn") send({ do: "sync", on: true });
        else if (what === "hide") send({ do: "friendHide", id: b.dataset.id });
        else {
            const f = friendAt(b);
            if (!f) return;
            if (what === "profile") send({ do: "open", handle: f.handle });
            else if (what === "play") playFriendSong(f);
        }
    }

    async function onViewMenu(event) {
        const f = friendAt(event.target);
        if (!f) return;
        event.preventDefault();
        event.stopPropagation();
        const m = await frLoad().catch(() => null);
        if (!m) return;
        const rect = event.target.getBoundingClientRect();
        const at = event.clientX || event.clientY ? { x: event.clientX, y: event.clientY } : { x: rect.left, y: rect.bottom };
        const icon = m.icons.icon;
        const items = [
            { id: "remove", label: "Remove friend", icon: icon("minus") },
            { id: "block", label: "Block", icon: icon("noPick") },
        ];
        // Only someone online can join; for the others it stays in the menu, greyed out.
        if (mashData()) items.unshift({ id: "mash", label: "Start a Mash", icon: icon("mash"), disabled: !onlineSet().has(f.handle) });
        m.menu.openMenu(null, items, {
            at,
            onPick(id) {
                if (id === "mash") {
                    send({ do: "mashInvite", handle: f.handle });
                    // The Mash pop-up shows the code and that the friend is invited.
                    if (typeof CustomEvent === "function") document.dispatchEvent(new CustomEvent("banana-mash-show"));
                }
                else if (id === "remove") {
                    setTimeout(() => m.menu.openMenu(null, [{ id: "remove", label: "Remove" }, { id: "keep", label: "Keep" }], {
                        at, title: "Remove " + f.name + " as a friend?",
                        onPick(pick) { if (pick === "remove") send({ do: "friendRemove", handle: f.handle }); },
                    }), 0);
                } else if (id === "block") {
                    setTimeout(() => m.menu.openMenu(null, [{ id: "block", label: "Block" }, { id: "keep", label: "Cancel" }], {
                        at, title: "Block " + f.name + "? This also removes them as a friend.",
                        onPick(pick) { if (pick === "block") send({ do: "friendBlock", handle: f.handle }); },
                    }), 0);
                }
            },
        });
    }

    // Switching the panel or the drawer to something else ends Friends there, as the header's buttons do between views.
    function onFriendsClick(event) {
        if (!fr.on || !event.target.closest) return;
        const lyrics = fr.where === "np" && event.target.closest('#np .nphead [data-act="lyrics"]');
        const upNext = fr.where === "fs" && event.target.closest("#fsQueueBtn");
        if (!lyrics && !upNext) return;
        // Already showing under Friends: the press only brings it back.
        const showing = upNext || lyrics.getAttribute("aria-pressed") === "true";
        closeFriends(false);
        if (showing) { event.preventDefault(); event.stopPropagation(); }
    }

    // What else can end Friends: the panel hidden, the window made small, Full screen or its drawer closed. What Friends
    // opened goes back as with its button: a panel it showed hides again, a Full screen opened for it closes.
    async function watchFriends() {
        if (!fr.on) return;
        const m = await frLoad().catch(() => null);
        if (!m || !fr.on) return;
        const gone = fr.where === "np"
            ? m.state.store.settings.showNowPlaying === false || narrow()
            : !m.fs.fsOpen() || !m.fs.fsQueueOpen();
        if (gone) closeFriends(true);
        else placeView();
    }

    async function seatFullscreenAction(on) {
        if (on === fr.action) return;
        fr.action = on;
        const m = await frLoad().catch(() => null);
        if (!m) return;
        if (on) m.fs.registerNowPlayingAction({ id: "friends", label: "Friends", icon: "friend", pressed: () => fr.on && fr.where === "fs", run: () => toggleFriends() });
        else m.fs.unregisterNowPlayingAction("friends");
    }

    async function drawFriends() {
        const data = friendsData();
        seatButton();
        seatFullscreenAction(!!status.available);
        if (!status.available) { if (fr.on) closeFriends(false); return; }
        sendOpen();
        if (!data) { drawView(); return; }
        const n = data.note;
        if (n && typeof n.n === "number") {
            // A note from before the page loaded was already shown.
            if (fr.note !== null && n.n !== fr.note && NOTES[n.what]) {
                const m = await frLoad().catch(() => null);
                m?.toast.toast(NOTES[n.what](typeof n.name === "string" ? n.name : "Someone"));
            }
            fr.note = n.n;
        } else fr.note = 0; // a new account counts its notes from 1 again
        drawView();
    }

    function startFriends() {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(FRIENDS_CSS);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
        document.addEventListener("click", onFriendsClick, true);
        document.addEventListener("visibilitychange", sendOpen);
        window.addEventListener?.("focus", lookAgain);
        if (typeof MutationObserver === "function") {
            const watch = new MutationObserver(() => { seatButton(); placeView(); });
            for (const sel of ["#bar", "#np", "#fs"]) {
                const node = document.querySelector(sel);
                if (node) watch.observe(node, { childList: true, subtree: sel !== "#np" });
            }
            const app = document.querySelector(".app");
            if (app) watch.observe(app, { attributes: true, attributeFilter: ["class"] });
        }
        if (typeof matchMedia === "function") matchMedia(NARROW).addEventListener?.("change", seatButton);
        setInterval(watchFriends, 500);
    }

    Object.defineProperty(window, "__bananaTopCard", { configurable: false, writable: false, value: accountCard });
    Object.defineProperty(window, "__bananaPic", { configurable: false, writable: false, value: putPic });
    Object.defineProperty(window, "__bananaAccount", {
        configurable: false,
        writable: false,
        value(next) {
            if (!next || typeof next !== "object" || typeof next.state !== "string") return;
            status = next;
            heard = true;
            if (!syncing()) { snap = null; atStart = null; }
            // Only test builds send it.
            if (Array.isArray(next.testHeard)) document.documentElement.dataset.accountHeard = next.testHeard.join(",");
            if (typeof next.testNow === "boolean") document.documentElement.dataset.accountNow = String(next.testNow);
            if (typeof next.testOpened === "string") document.documentElement.dataset.accountOpened = next.testOpened;
            drawGroup();
            drawLeaving();
            drawFriends();
            // Listen together's pop-up and invite card draw from this.
            if (typeof CustomEvent === "function") document.dispatchEvent(new CustomEvent("banana-mash", { detail: mashDetail() }));
            if (Array.isArray(next.likesIn)) applyIncoming(next.likesIn);
        },
    });

    function start() {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(css);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
        document.addEventListener("click", onClick, true);
        const dialog = document.querySelector("#settings");
        let asked = 0;
        // Should the first status get lost, the page asks again after a moment, and when Settings opens without one.
        const ask = () => { if (!status.available && Date.now() - asked > 2000) { asked = Date.now(); send({ do: "status" }); } };
        if (dialog) new MutationObserver(ask).observe(dialog, { childList: true, subtree: true });
        load().catch(() => {});
        send({ do: "status" });
        setTimeout(() => send({ do: "status" }), 2000);
        send({ do: "tz", minutes: Math.max(-840, Math.min(840, -new Date().getTimezoneOffset())) });
        setInterval(watchLikes, 1500);
        setInterval(() => send({ do: "tz", minutes: Math.max(-840, Math.min(840, -new Date().getTimezoneOffset())) }), 3600000);
        // Put away yesterday, the card is back today.
        setInterval(drawLeaving, 60000);
        startFriends();
    }
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start, { once: true });
    else start();
})();
