# Banana Privacy Policy

Last updated: December 25, 2026

This policy explains what the Banana app does with information. It describes Banana 0.2.4 and the source code on the main branch at the date above. Older builds and later versions may behave differently; the version of this file that matches the code you use is the one that applies. This policy does not cover GitHub, SoundCloud, Spotify, Discord, Apple, Microsoft, Cloudflare, Discloud or Proton. Those services have their own policies, linked at the bottom. The Banana website has [its own privacy policy](https://bananatunes.com/privacy) too.

## Coming changes

**A new rule:** from January 25, 2027, a new optional feature that does nothing until you set it up is described in this file on the day it comes out, without 30 days' notice. Until then, the [rule in version 0.1.1](https://github.com/banana-music/banana/blob/v0.1.1/PRIVACY.md#changes-to-this-policy) applies.

## Who runs Banana

The controller for Banana is insxnsive, the Banana maintainer. For privacy requests, email support@bananatunes.com. Bug reports go to the GitHub Issues page linked below.

### Privacy emails

The Banana maintainer reads and answers privacy emails himself. Since December 24, 2026, the address for them is support@bananatunes.com. Mail sent to it goes to the maintainer's own mailbox at Proton. The earlier addresses, nate@insxnsive.works and insxnsive@proton.me, still reach the same mailbox. Emails are used only to answer and follow up on that request. They are kept in his email account for as long as needed for that, with no fixed retention period, until he deletes them. You can ask for your emails to be deleted by writing to the same address. Proton's own privacy policy applies to how it stores mail.

## The short version

- Banana runs on your device. A Banana account is optional. If you sign in to one, Banana sends the songs you play and like to the Banana website until you turn Sync off or sign out ([details](#banana-account)). Without one, your listening history isn't uploaded to the Banana project. A build can have the address of one small server, which Banana asks only for an Apple Music token, when Apple's own can't be used. The server may have none to give. It uses your IP address to limit how often it can be asked ([details](#backup-token-server)). Banana has no analytics, advertising or crash or diagnostic uploads, and it never uploads your music files.
- Banana keeps its files on your PC in `%LOCALAPPDATA%\Banana`. That includes your likes, playlists and play counts, so they are there the next time you open Banana.
- Banana contacts other services for its features. With the Apple Music helper installed, Banana loads Apple's music page and MusicKit and tests the web player token with Apple when you press Sign in, and at each start while you may be signed in. Google's Widevine component updater can also be contacted then. If you turn on Apple Music artist art, Banana also asks Apple about the Spotify and SoundCloud artists you open, without an account ([details](#apple-music-artist-art)). Other contacts are SoundCloud for public links and artwork, LRCLIB for lyrics unless you turn that off (and Apple, for Apple Music songs LRCLIB doesn't have), GitHub to see whether a newer Banana is out, for optional add-ons and for the theme gallery when you open it, and services you reach through an installed add-on.
- Discord sharing is off by default. Online lyrics are on by default: Banana sends the title, artist, album and length of songs you play to LRCLIB, and asks Apple about Apple Music songs while you are signed in ([details and how to turn it off](#online-lyrics-lrclib)). Add-ons are optional. Installing a listed add-on from Settings also turns it on.

## What stays on your PC

Banana keeps its files in `%LOCALAPPDATA%\Banana` unless you chose another data folder with a test build.

| File or folder | What it holds |
| --- | --- |
| `prefs.json` | App settings such as volume, mute, keep in tray, media keys, resume, sound and output choices, artwork preference, folder watching, the Discord, online lyrics and update check switches, the newest version whose update notice you put away, whether the first-run tour was dismissed, the genres you set on playlists, how much earlier or later you set the lyrics of up to 512 songs (by the song's library, catalog or track ID, or its SoundCloud link), whether Banana may show your Spotify library, whether Home shows SoundCloud and whether you put its button away, your answer about Apple Music artist art, and a yes or no for whether you may be signed in to Apple Music on this PC. If Banana can't use the file, it resets the settings with **Find lyrics online** off and tries to keep a copy of the file beside it as `prefs.json.damaged`, replaced the next time this happens. |
| `mini-window.json` | The position and size of the mini player window. |
| `library.json` | The music folder paths you added, up to 16. |
| `account.json` | Only while you're signed in to a Banana account: your name and username there, whether Sync is on, the plays and like changes that wait to be sent, what Banana knows of your likes on the website and when they changed, the friend requests you put off with **Not now**, whether your account is about to be deleted and on which day, whether you pressed **Keep my account**, and a short code that ties the file to this PC's key. The key itself isn't in it. Signing out deletes the file. |
| `listener.json` and `listener.backup.json` | What you made in Banana: likes, playlists and playlist folders, followed artists, songs and artists you asked Banana not to recommend (their titles, names, genres and IDs, and until when), recently played songs, play counts, whether you have connected Apple Music before, page settings such as theme, accent, zoom and the service songs play from, sort orders and the layout of the window. The second file is an older copy, used if the first is damaged. A damaged file is kept beside them with `.damaged` at the end of its name. |
| `library-cache.json` | A scan cache: file paths, file sizes and modification times, tags read from your files (title, album, artist, genre, release date, track and disc numbers, duration), cover references and counts of skipped files. |
| `art\` | Cached cover images taken from your files or their folders. The cache is capped at about 4 GB. When it needs room, Banana deletes covers that no song uses any more. **Clear cache** deletes them all. |
| `playback.json` | Resume state when you leave Resume on: the current local song ID, its position, upcoming local song IDs, which of them Autoplay or related songs added, shuffle and repeat. Turning Resume off asks Banana to delete this file; if removal fails, it can remain until you delete it. |
| `logs\webview.log` and `logs\webview.old.log` | A small log about the app window, Apple Music and Soloist, with times and fixed event words for the steps of a start, slow responses, window rebuilds, WebView2 failures and failed Apple Music requests, and for failed GitHub requests (the kind of failure or the status number, and whether a proxy is set). For an Apple Music song that did not play it also keeps Apple's short reason code, not the song. If you set Soloist up, or Spotify refuses your account, it keeps the steps of the setup and how far each song got: which player it went to, Soloist starting, signed in or ending, and the kind of each event. It never holds your key, your account, a song or a port. |
| `Soloist\` | Only if you set up [Spotify Soloist](#spotify-soloist): a copy of the program you downloaded, the key and pairing that Soloist saves, its cache, and Banana's few settings for it. |
| `themes\` | Color themes you put there yourself or install from the [theme gallery](#theme-gallery). Banana changes or removes only a theme that it installed from the gallery and that you have not edited, and only when you ask. |
| `soloist-remove-pending` | An empty file, there from an uninstall of the Spotify add-on until Soloist is deleted. |
| `spotify-refused.json` | Written once a Spotify song has played through the add-on, or once Spotify refuses one. It holds whether a song has played, a short code for each of the last refused songs (up to three, to tell them apart; not their names or Spotify IDs), and whether Spotify refuses the account. A song that plays through the add-on clears the refusal. Banana uses it to decide when to offer Soloist. No account name. Disconnecting Spotify deletes it. |
| `addons\` and `addons.json` | Optional add-on files, which add-ons are on, file hashes used to check them, and records of signed catalog releases. |
| `WebView2\` | Browser profile folders for the interface, the SoundCloud widget and the temporary SoundCloud sign-in window. The interface and SoundCloud widget run WebView2 in InPrivate mode, except the SoundCloud widget while you have chosen an output device other than the Windows default (see SoundCloud below). |
| `apple-player\` | Profile folder for the hidden Apple Music helper, created when the helper first starts. It holds Electron and MusicKit data, including cookies and local storage that can keep an Apple Music sign-in. Signing out clears both. If Banana closes before the helper has signed out, it does so at the next start; `prefs.json` holds only a yes or no for that. |

`listener.json` holds no sign-in, token or account name, and no list that a connected account returned, except that songs you like on the Banana website join your likes there. Local songs are saved by their Banana ID, which is made from the file's path. The path itself is not in this file. For a song you liked from Apple Music it holds the catalogue ID, title, artist, album, duration and when you liked it. For a song you liked from SoundCloud it holds the public link, title, uploader, duration and when you liked it. Banana writes the file about a second after a change and when you quit. With a Banana account and Sync on, your likes are sent as described in [Banana account](#banana-account).

While the interface is open, the page also uses browser web storage. The interface runs WebView2 in InPrivate mode, so this storage is gone after you quit.

- `sessionStorage` key `banana.appleSaved.v1` holds Apple playlists you saved for the current app window and is cleared when that window closes.

The profile folders are removed when you delete `%LOCALAPPDATA%\Banana`; any data WebView2 or the Apple helper keeps there goes with it.

If you turn on **Open Banana when Windows starts**, Banana writes its executable path to the per-user Windows registry value `Banana` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Turning the switch off deletes that value. Banana records it nowhere else.

If you install an add-on, the add-on gets its own Windows AppContainer named `Banana.Addon.<id>`, with a data folder under `%LOCALAPPDATA%\Packages`. Banana exposes the folder to the add-on as `BANANA_ADDON_DATA`. The add-on may keep its own settings or sign-in there.

Banana only reads your music files.

The first time you search for three or more words, for four or more characters of a language written without spaces such as Japanese, or with `lyrics:`, Banana reads the lyrics in your songs' tags and `.lrc` files so it can find a song by a line. It keeps them in memory until it closes.

While it saves settings, a library scan or artwork, Banana can write a temporary file ending in `.tmp` in its data folder.

When you use a Copy or Share command, Banana puts that text on the Windows clipboard, such as a title and artist, a link or a local file path. Deleting Banana's folder does not clear the clipboard.

### What you type in Search

Banana looks through your own songs, including their lyrics, on your PC. Other services get your words as you type, after a short pause, depending on the source picked at the start of the search box:

- **All sources:** Apple Music, and each add-on you have turned on that offers search.
- **Apple Music or one add-on:** only that one.
- **On this computer:** nobody. Pick it before you type if the words should stay on your PC.

Words after `lyrics:` go to Apple Music but not to add-ons. The source you picked stays until you change it or restart Banana. **Find lyrics online** has no effect on search, and searching by lyrics sends nothing to LRCLIB.

The last eight searches are kept only in memory, for the **Recent searches** list in Search. They are gone when you quit, and you can remove one or clear them all there.

**Recently played.** Banana remembers the songs you play in it and shows them on Home, under **Jump back in**. It keeps the last 50 songs from your PC, and it can keep the last 50 from Apple Music, SoundCloud and Spotify together. If Banana 0.2.0 or later is your first version, the songs from these services are kept from the start. If you used an earlier version, Banana asks you once on Home. Until you press **Yes** there, it saves none of them, and they show only until you quit. For a song from a service it saves the title, artist, album and length, and the ID or public link that plays it again. When Home shows one of these songs without its cover, Banana searches Apple Music for its title and artist, or asks Spotify for it by its ID, with your account. The list is in `listener.json`. To delete the saved songs from these services and save no more, turn off **Remember songs from Apple Music, SoundCloud and Spotify** in Settings, under Playback. Songs from your PC stay in the list. To empty the whole list, press **Clear** there. The older copy in `listener.backup.json` can hold the songs until Banana next replaces it, at the latest the next time you start Banana. Spotify songs also leave the list when you sign out of Spotify, or turn off or uninstall its add-on, and Apple Music songs when you sign out of Apple Music.

### Windows media controls

Banana passes the current track's title, artist, album, duration and playback state to the Windows system media controls on your PC, so the media keys, taskbar and lock screen can show them.

### Online lyrics (LRCLIB)

**Find lyrics online** is on by default. You can turn it off in Settings, under Playback. While it is on, Banana asks [LRCLIB](https://lrclib.net) about every song you play that has no lyrics of its own, as soon as it starts, and about the next song in Up next, also while lyrics are closed. It sends the song's title, artist, album and length, over HTTPS to `lrclib.net` only. If LRCLIB doesn't know the song by those names, Banana searches there once more with just the title and the first artist. The request names the app and its version, and LRCLIB sees your IP address, as any website does.

Turning the switch off drops every lookup that is still waiting; a request already on its way cannot be taken back. A song skipped before its request goes out is not sent. Nothing is looked up while a restored queue is paused and lyrics are closed.

Banana does not send file paths or file names, and does not look up a local file whose tags lack a title or an artist. It does not look up a SoundCloud set, and private SoundCloud links cannot be added to Banana. Lyrics from LRCLIB are kept in memory until Banana closes. They are not written to disk or to the log. LRCLIB's handling of requests is its own; Banana does not control it.

If LRCLIB has no lyrics for an Apple Music song and you are signed in to Apple Music, Banana then asks Apple for them. This covers the song playing and the next one in Up next, also while lyrics are closed. It uses the same switch: turn **Find lyrics online** off, or sign out of Apple Music, and Apple is not asked. The request goes to `amp-api.music.apple.com` with the song's Apple Music ID (not its title or artist), your store country and the sign-in the player already uses. These lyrics are kept in memory until you sign out or close Banana. They are not written to disk or to the log, and Banana does not show them on Discord.

## How to delete this information

1. If you're signed in to a Banana account, press **Sign out** in Settings, under Accounts, while you're online. To delete what the website holds, use its own settings.
2. While Banana is open, turn off **Open Banana when Windows starts** if it is on, so Windows does not open Banana again at your next sign-in.
3. If you set up Spotify Soloist and want to keep the Spotify add-on, choose **Remove** under **Use Soloist** in Settings, under Accounts. Uninstalling the Spotify add-on removes Soloist too.
4. While Banana is open, use **Uninstall** in Settings for each add-on you want removed. Uninstall stops the add-on and attempts to delete its add-on folder and its AppContainer sandbox data. Either step can fail and leave files behind.
5. Use **Clear cache** if you want cached artwork removed now, and turn off **Discord** and **Resume** if you want those stopped. Turning off Resume asks Banana to delete `playback.json`.
6. Quit Banana, then delete `%LOCALAPPDATA%\Banana`. To remove only your likes, playlists, play counts and page settings, delete the files in it whose names start with `listener` instead.
7. Check for leftovers:
   - If you deleted the folder before signing out of a Banana account, or the website couldn't be reached, remove `Banana.Account.v1` and `Banana.Account.Revoke.v1` in Windows Credential Manager and disconnect this PC at https://bananatunes.com/settings/listening.
   - If the startup switch was on and the value `Banana` is still under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, delete it there.
   - Check `%LOCALAPPDATA%\Banana\addons` and `%LOCALAPPDATA%\Packages` for an add-on folder or `Banana.Addon.<id>` package data that Uninstall could not remove.
   - Banana 0.1.0 could leave `%LOCALAPPDATA%\Banana\WebView2\spotify-signin` behind after a Spotify sign-in. Delete it after Banana has quit.
   - If SoundCloud sign-in cleanup failed or Banana crashed, delete `%LOCALAPPDATA%\Banana\WebView2\soundcloud-signin` after Banana quits. To remove a saved SoundCloud sign-in that Banana could not delete, remove `Banana.Addon.soundcloud-web.Session` in Windows Credential Manager.
   - If you opened an Apple Music library playlist, Banana stored a random key for playlist genres in Windows Credential Manager. Remove `Banana.PlaylistGenre.v1` there.
   - If anyone ran `banana-musickit-token`, remove the Apple developer token it stored in Windows Credential Manager with `banana-musickit-token --remove` or through Windows Credential Manager.
   - Signing out in Banana clears the Apple helper's cookies and local storage. If a sign-in still remains, delete `%LOCALAPPDATA%\Banana\apple-player` after quitting.
   - Spotify sign-in happens in your default browser, so its cookies and site data are in your browser's profile, which Banana does not control or clean. Clear them through your browser.

If Banana came from its Windows installer, remove the program in Windows Settings under **Installed apps**. Do steps 1 to 4 first, because they need Banana. Removing the program deletes its own folder, `%LOCALAPPDATA%\Programs\Banana`, and the startup value above. It leaves everything else in this list, so installing Banana again brings back your likes, playlists and settings. Steps 6 and 7 delete the rest.

If you only need to remove one thing, **Clear cache** deletes cached artwork, **Disconnect** or **Uninstall** handles an add-on, and the **Resume** and **Discord** switches stop those features. If removing `playback.json` fails when you turn Resume off, delete it with the data folder after quitting.

Without a Banana account, the Banana project has no copy of this information, so deleting it on your PC removes it from Banana. With one, the plays and likes Banana sent stay on the Banana website until you delete them or your account there. Records held by other services, such as GitHub, SoundCloud, Spotify or Discord, are not deleted by this and need to be handled through those services. Separate credentials or browser data are covered by the leftover checks above.

## Who Banana contacts

### Banana account

A Banana account is optional. Nothing in this section happens until you press **Sign in** under **Banana account** in Settings > Accounts.

The Banana website, at https://bananatunes.com, is run by insxnsive, the Banana maintainer. Requests to it pass through Cloudflare to Discloud, which hosts the website and its database. Your data may be stored outside Brazil. The website's [own privacy policy](https://bananatunes.com/privacy) says what it keeps, for how long, and how to download or delete it.

**Signing in.** Banana opens the website in your browser and you sign in there. When you press **Connect** on the website, the browser hands Banana a one-time code on your own PC, at `127.0.0.1`, and Banana trades it for a key the website makes for this PC. Banana keeps the key in Windows Credential Manager. Banana never writes the key to a log.

**What Banana sends.** Sync is on as soon as you sign in. While it's on, Banana sends:

- **Songs you play.** A song counts once you've heard half of it or 4 minutes, whichever comes first, and at least 30 seconds. A song of unknown length counts after 4 minutes. One of 30 seconds or less never counts. For each play Banana sends the title, artist, album and length, the service it played from, when it started, how much you had heard when it counted, and your PC's offset from UTC. For Apple Music catalogue songs and Spotify songs it adds the service's public song ID, and for SoundCloud songs the public link. Songs from other add-ons aren't sent.
- **Songs you like and unlike in Banana**, with the same song details and the time. After you sign in, Banana asks whether to add the songs you already like. It sends those only if you press **Add them**.
- **The song that's playing**, so your friends can see it. Banana sends it once you've heard 10 seconds, and again every minute while it plays, with the song's title, artist, album and length, and its public ID at Apple Music or Spotify, or its SoundCloud link. It does this only while **Who can see what you're listening to now** on the website isn't "No one" and **Pause history** is off. When you pause or stop, turn Sync off, sign out or quit, Banana tells the website that nothing plays. The website keeps the song only in memory, forgets it 3 minutes after Banana last sent it, and never adds it to your history.
- **Whether Sync is on**, so the website can show it.

**Songs from your PC are sent too:** their title, artist, album and length, as the file's tags give them. Banana never sends the file, its name or its folder. If a song has no title of its own and Banana shows the file's name instead, that song isn't sent. Banana can't tell when a program wrote a file name or other private text into the tags, and such text is sent like any title. Songs you uploaded to your own Apple Music library are never sent.

The website also sees your IP address and your version of Banana, and it knows this PC as "Windows PC", not by its real name. While Banana is open with Sync on, it asks the website about every 10 minutes for new likes and every 15 minutes for your settings, also when nothing plays. If you're offline, up to 10,000 plays and 20,000 like changes wait on your PC and go later. Plays from before you signed in are never sent.

**What Banana gets back:** your name and username, whether **Pause history** is on, your choice for who can see what you're listening to now, whether someone asked us to delete your account and on which day that happens, and the songs you like and unlike on the website. Banana makes the same change in its own Liked songs when it can place the song on this PC, and never in your Apple Music, Spotify or SoundCloud account. Right after you sign in it only adds songs.

**Friends.** While Sync is on, Banana asks the website whether somebody wants to be your friend, so the Friends button can show a dot: every 15 minutes, and as soon as the website says that your friends or requests changed. While Friends or the Mash pop-up is open and Banana's window shows, it also reads your friend list on such a change, when you come back to the window and every 5 minutes, and it asks every 30 seconds which friends are online and what they're listening to. It gets their names and usernames, and, for those online, a key for each of their open Bananas, and the title and artist of their songs. It downloads their pictures from the website and keeps them in memory until you close it. When you add, remove, block or invite a friend, Banana sends that username. You accept a request on the website. If you press **Not now**, Banana keeps that request's ID in `account.json` to keep it hidden. A click on a friend's song plays it from this PC if you have it, or searches Banana for its title and artist, which [searches the services you use](#who-banana-contacts) like any search. While Banana is open with Sync on, our server knows it and shows your friends that you're online, unless you choose that no one sees it. It forgets this at the latest two minutes after you close Banana. With Sync off, none of this is sent.

**If someone asks us to delete your account,** Banana shows it with the day, and the button **Keep my account**. When you press it, Banana tells the website that the account stays, also with Sync off, and tries again until the website has it or refuses it, or you sign out. If the website refuses it, Banana tells you to press the button on the website instead. With Sync off, Banana doesn't ask the website about this, so a new one shows only on the website.

**How to stop it:**

- **Turn off Sync** in Settings > Accounts. Banana tells the website once that Sync is off, deletes the plays that wait, and then sends nothing, unless you press **Keep my account**. Likes you make while Sync is off are never sent, unless you later press **Add them**. Like changes that were already waiting stay on your PC and go if you turn Sync on again.
- **Turn on Pause history** on the website. Banana stops counting plays the next time it asks, which can take 15 minutes, and the website drops any play that started during the pause. Your friends stop seeing your song right away. Likes are still sent.
- **Sign out** in Banana. This deletes everything that waits and cancels the key on the website. If the website can't be reached, the key stays in Windows Credential Manager until Banana has cancelled it, and Banana keeps trying, also after a restart. Songs that came from your likes on the website stay in Liked songs.

If the website stops accepting the key, for example because you disconnected this PC at https://bananatunes.com/settings/listening or deleted your account, Banana deletes the key and everything that waits.

### Mash

Up to 8 people can hear the same songs at the same time over the internet, and two on one network. With a code, it works without a Banana account.

The host's Banana tells the others which song plays, by its title, artist, album and length, whether it plays and where it is. Each of the others tells the host's whether it has the song and how far its copy is from the host's. For a song from Spotify, Apple Music or SoundCloud, the host's Banana also sends the song's ID or link there and, when Banana knows it, its ISRC, the code of the recording. A SoundCloud link names the page of whoever uploaded the song. If you play your own upload, that's your page. The host's Banana also sends its songs up next, with the same details. When you add a song, your Banana sends the same details about it to the host's. Everyone's name, username and picture go along if they have an account. These messages are sealed with a key made from the code, so only someone who has the code can open them. Over the internet, Banana downloads the pictures from the Banana website.

When you invite a friend, Banana locks the code for your friend's Banana. The lock and the invite both go through our server, which deletes the invite after two minutes. To limit invites, it remembers for about 11 minutes whom you invited.

When the host plays a song from one of these services and you don't have it on your PC, Banana looks it up on up to two of your services, starting with the host's if you use it. On the host's service it uses the ID or link, on another one the title and main artist, and on Apple Music also the ISRC. Spotify and Apple Music see this with your account. SoundCloud gets it without an account and sees your IP address. If the song can't play for you, the host's Banana learns that, but not why.

- **On this network only:** the two PCs connect directly, so each one sees the other's address on your network. To find a session, the guest's Banana asks the PCs on the network, and the host's Banana answers while it waits. Nothing goes to the Banana website.
- **Over the internet:** the messages go through the Banana website's server at https://bananatunes.com. The others don't see your IP address. While the session runs, the server knows everyone's IP address and when it started, in memory only, and it forgets the session when it ends. Its counts against abuse keep an IP address for up to about 11 minutes, and the first part of the session's code stays for an hour, so nobody else gets the same one. Like the website, this connection passes through Cloudflare and Discloud. When an HTTP proxy is set in Windows or in `HTTPS_PROXY`, the connection goes through it, and that proxy then sees that Banana contacts bananatunes.com. With another kind of proxy, the connection goes there directly.

A session ends when the host leaves or quits Banana, or when the last guest does. The songs you hear in it count as songs you play, like any other.

### SoundCloud

Banana contacts SoundCloud when you use a public SoundCloud link:

- When you paste a public link, or play a song from an add-on's search results, and when a song from SoundCloud that you liked or recently played is shown without its cover, Banana asks SoundCloud's oEmbed service for the title, uploader and cover address. The request includes the public link. If a cover is offered, Banana downloads it from SoundCloud's picture server (a host ending in `sndcdn.com`).
- When SoundCloud search results or related songs come through an installed add-on, Banana downloads their covers from the same picture server. On an artist's page it also downloads the artist's own banner from there. These pictures stay in memory only.
- If you sign in to SoundCloud and the installed add-on supports it, the add-on asks SoundCloud for your account's liked songs, your playlists (private ones included), the playlists you liked and the artists you follow, and Banana shows them. The add-on sends your SoundCloud session with these requests, over HTTPS and only to SoundCloud's own API at `api-v2.soundcloud.com`. Playlists are read when you sign in and when Banana starts while you are signed in; liked songs and artists are read when you open them, and when you open Home while SoundCloud is shown there. Banana downloads their pictures from SoundCloud's picture server without the session. Banana only reads these lists.
- When you play a SoundCloud link, a hidden SoundCloud player runs in its own WebView2 window. It loads SoundCloud's player script and player page from `w.soundcloud.com` and passes the public track or playlist link. In the last 15 seconds of a song it loads the player page of the next SoundCloud song in the queue the same way, or up to 20 seconds before the end when a long Crossfade is on. With Crossfade on, the next song starts to play before the one before it has ended, and the page is also loaded when that one is from your PC or Apple Music. SoundCloud then handles the stream, and it receives normal web request information such as your IP address, browser details and the link of each song it loads. Because of the loading ahead, that includes a next song that you then skip or remove. SoundCloud's own policies apply to that.
- With the SoundCloud add-on on, Banana can ask SoundCloud for songs similar to one you play: when the last song in Up next is a SoundCloud song that starts with Autoplay on, and when you pick a single SoundCloud song in search, whatever the Autoplay setting says. The add-on sends that song's public link, and then its SoundCloud number, to SoundCloud's API without your account. SoundCloud also sees your IP address.

Home can have a SoundCloud part. It is on if you installed the SoundCloud add-on in a version that has it. If you had the add-on before that, it stays off until you press **Show SoundCloud on Home**. You can turn it off again in the menu on the SoundCloud row in Settings, under Accounts. Banana remembers the choice as a yes or no in `prefs.json`.

While it is on, the add-on asks SoundCloud for these shelves when you open Home, which is also the page Banana starts on. Trending songs and the playlists SoundCloud picks for everyone are asked for without your account. For **More from** an artist, it sends that artist's public link: an artist you played since Banana started, or one from your liked songs if you are signed in. If you are signed in, it also uses your SoundCloud session to read your liked songs, your playlists, the artists you follow, the songs you played lately on SoundCloud, new songs from artists you follow and the picks SoundCloud makes for you. SoundCloud also sees your IP address. Banana keeps the answers in memory and does not save them. It downloads the covers from SoundCloud's picture server without your session.

The separate SoundCloud widget profile is `%LOCALAPPDATA%\Banana\WebView2\soundcloud`, and the widget runs WebView2 in InPrivate mode while the output device is the Windows default (another device changes this, as described below). The verified SoundCloud add-on can also open SoundCloud's sign-in page in a separate WebView2 window with a temporary profile at `%LOCALAPPDATA%\Banana\WebView2\soundcloud-signin`. You enter your password on SoundCloud's page. Banana reads the SoundCloud session cookie from that window, passes it to the verified add-on, and saves it in Windows Credential Manager as `Banana.Addon.soundcloud-web.Session` if the add-on accepts it. The saved session lets the add-on sign in again on startup. If SoundCloud cannot be reached or does not answer then, Banana hands the session to the add-on again up to four more times over the next few minutes. Banana attempts to clear the temporary profile when the window closes, and tries again at its next start if one was left behind (if the folder is still there after Banana quits, delete it). A crash, or a Windows sign-out, an update or the uninstaller ending Banana during a sign-in, skips the clean-up when the window closes. After an uninstall there is no next start, so delete the folder by hand. It attempts to remove the saved session when you disconnect, replace the sign-in or uninstall the add-on. If a saved session fails to restore, Settings offers **Forget saved sign-in**.

The lists of your SoundCloud account stay in memory while Banana runs. Banana does not write them to its own files or to the page's web storage, and they are kept apart from likes and playlists you make in Banana. They disappear when you disconnect, sign in to another account or quit. Songs already in Up next stay there until you clear it or quit. A song you play or like in Banana is then handled like any other SoundCloud song.

If you choose an output device other than the Windows default, WebView2 only lets the SoundCloud player use it outside InPrivate mode. The widget then uses a folder named `%LOCALAPPDATA%\Banana\WebView2\soundcloud-output-0` (or with a higher number), which can hold SoundCloud's cookies and cache until Banana removes it: at its next start, or before the player is opened again. A folder that is still in use then is removed the next time. Banana never opens a player in a folder that still has files in it. While the device is chosen, the SoundCloud player page is allowed to list your output devices by name so that it can play on that one. It is not given your microphone or camera. The hidden Apple Music player page has the same permission for output devices.

### GitHub

Banana contacts GitHub to see whether a newer Banana is out, and for the optional add-ons listed in its catalog. The [theme gallery](#theme-gallery) uses it too.

**Newer versions of Banana.** While **Check for updates automatically** in Settings under System is on, which it is by default, Banana asks GitHub for the newest release of `banana-music/banana` once each time it starts, then about once a day while it stays open, and again about an hour after a check that got no answer. **Check now** asks again when you press it, also while the switch is off. The request does not include your version: Banana compares on your PC. It reads only the version number from the answer and does not save the result. If it is newer than yours, a notice offers to update Banana or to open that release page in your browser. When you press **Update**, Banana downloads that release's signed update file and its installer from GitHub, checks both, and starts the installer, which closes Banana and opens it again. To stop these automatic checks, turn the switch off. A check that was already sent when you turn it off still finishes.

**Add-ons.**

- When you click **Install** or **Update** for a listed add-on in Settings, Banana asks GitHub for that add-on's newest release and downloads the signed file list and files. The repositories are fixed in Banana: `banana-music/banana-soundcloud`, `banana-music/banana-spotify` and `banana-music/banana-lastfm`.
- Banana checks each installed add-on folder whose id matches its catalog, such as `soundcloud-web` or `spotify-librespot`. This includes a matching folder even if the add-on is turned off or was copied in by hand. While **Check for updates automatically** in Settings under System is on, it checks once each time it starts, then about once a day while it stays open, and when you open Settings on Accounts or Audio quality if the last check is at least an hour old. A check that got no answer is tried again about an hour later. Turn the switch off to stop these automatic checks. **Check for update** under Settings > Accounts runs the same check when you press it, also while the switch is off. Each check reads the newest release and its signed file list. If the newest version is newer than the installed one, Banana downloads that release's manifest file, then validates and parses it against the list to see whether this Banana can read it.

Banana asks `github.com` release pages, not GitHub's API. Like its other requests, these go through the proxy set in Windows or in `HTTPS_PROXY` when there is one, and that proxy then sees which host Banana contacts. Banana sends these requests with the user agent `Banana`, without a GitHub account token and without information about your library. GitHub receives normal request details such as your IP address, the time and the requested address. With no installed add-on folder matching a catalog id, Banana makes no add-on update request.

### Theme gallery

Pressing **Browse** under Settings, Appearance asks GitHub for the newest release of the `banana-music/banana-themes` repository and downloads its list of themes. Installing uses the list that was already downloaded. GitHub receives the request like any other download, with your IP address. Banana sends only the word `Banana` about itself, through your PC's proxy when one is set.

### Add-ons you choose to install

An add-on is a separate program. Banana lists three add-ons. The app labels two of them **Unofficial**: SoundCloud (use at your own risk) and Spotify (needs Premium, use at your own risk). The third, [Last.fm](#lastfm), uses Last.fm's own API. Banana downloads them from their GitHub releases. Clicking **Install** on one of them also turns it on once its checks pass. An **Update** of an add-on that was already on keeps it on; an update of one that was off leaves it off. You can also copy another add-on's folder into Banana's add-ons folder by hand. Banana does not install or vouch for copied add-ons.

Enabled add-ons start automatically on later launches after the main window has loaded. While an add-on is on, Banana sends it what it needs for the task: search text you type, artist or collection requests, track IDs and playback controls, or account status and sign-in requests. A search across all sources sends your typed search text to every enabled add-on that offers search. The add-on answers with results and status. It runs in its own AppContainer with internet access and one writable folder, so it can contact its own service and keep its own data there. When a proxy is set in Windows or in `HTTPS_PROXY`, Banana passes its address to add-ons, and that proxy can then see which hosts they contact. When the proxy refuses the Spotify add-on's connection to Spotify, the add-on connects without it. Banana does not pass on a proxy that runs on your PC, or one whose address contains a user name or password.

An add-on's network activity is between that add-on and the service it talks to. Each add-on shows its own disclaimer in Settings. Read an add-on's own information before using it. Spotify sign-in is described next.

### Last.fm

Scrobbling is an optional add-on, listed in Settings under Integrations as **Last.fm**. Nothing goes to Last.fm unless you turn it on and connect your Last.fm account.

- **What Banana hands to the add-on.** For songs from Apple Music and from the Spotify add-on only: the artist, title, album and length, when you started it, and when you pause, resume, skip ahead or stop. Nothing about songs from your PC, songs you uploaded to your Apple Music library, SoundCloud or the demo. No file paths, account names or other sign-ins. Only the signed release of the add-on that Banana installed is told anything, and only while it is connected.
- **What goes to Last.fm.** For each song you play for half its length or 4 minutes (songs of 30 seconds or less don't count): the artist, title, album, length and the time you started it, with the key that stands for your Last.fm account. The add-on sends these in groups, so they can arrive late. Each song is also sent once you've heard 30 seconds of it, so your Last.fm profile shows it while it plays. A song you skip earlier isn't sent. Last.fm sees your IP address and ordinary request details, and handles all of this under its own privacy policy.
- **Signing in.** You sign in and allow the add-on on Last.fm's own page in your browser. Banana and the add-on never see your password.
- **What stays on your PC.** In the add-on's own data folder: the session key, your Last.fm user name, and the plays that could not be sent yet (the newest 1,400, for at most 14 days). After Last.fm answers that it gets too many requests, also the time when the song playing now may be sent again, a day later.
- **How to stop it.** Turning the **Last.fm** switch off stops the add-on, so nothing more is sent, the song playing now included. It keeps the sign-in for next time. **Disconnect**, in the row's menu, deletes the session key, the user name and the waiting plays. **Uninstall** removes the add-on and its data. What Last.fm already has stays there until you delete it on Last.fm, where you can also withdraw the add-on's access.

### Spotify sign-in

Spotify is available only through the optional add-on whose catalog id is `spotify-librespot`, listed in Settings as **Spotify (unofficial)**. Its listing says it needs Spotify Premium. If the add-on is installed and on, choosing **Connect** starts Spotify's device sign-in flow. Settings then shows Spotify's address and a code, and **Open link** opens that address in your default browser. For the signed release of that add-on that Banana installed itself, Banana opens the address in your default browser on its own when you choose **Connect**. If you copied the add-on in by hand, or its files changed after the install, its row says **Not from Banana** and the browser opens only when you choose **Open link**. You sign in on Spotify's page in your browser, which uses its own profile, cookies and site data. Banana does not see that page, your password or its cookies.

Banana 0.1.0 opened that page in a sign-in window of its own, with a temporary profile folder at `%LOCALAPPDATA%\Banana\WebView2\spotify-signin`. Later versions don't use that window, and Banana deletes a folder left from it at its next start. If the folder is still there after Banana quits, delete it.

The add-on, not Banana, completes the sign-in and keeps the resulting Spotify sign-in in its own AppContainer folder. It also keeps songs it has played there, up to 128 MiB, and the files of songs it is downloading. **Disconnect** asks the add-on to sign out, which deletes the sign-in and those songs. **Uninstall** stops the add-on and attempts to delete its folder and sandbox data; the leftover checks above cover files that remain. Spotify, and any sign-in provider you choose, receive normal web request data and handle the account under their own policies.

When the Spotify add-on shows results, Banana itself downloads their pictures from `i.scdn.co`, Spotify's picture server. That includes the wide picture at the top of an artist's page: an add-on release that supports it asks Spotify for its address, in one more request with your Spotify sign-in each time it reads an artist's page. Spotify sees your IP address and which picture was asked for. The pictures stay in memory. With the add-on turned off, new searches and pages do not go to it, so Banana asks for no pictures for them.

Home can show **More from** shelves for Spotify, but only while Banana may show your Spotify library, a choice described below. Without it, Banana asks Spotify for an artist's page only when you open one. With it, while Home is open and the Spotify add-on is on and signed in, the add-on asks Spotify for the pages of the artists whose Spotify songs you played last since Banana started, up to three artists at a time. When you played fewer than three, the artists of your newest liked songs fill the rest. It asks for one page at a time, starting with the artist you played last. These requests go with your Spotify sign-in, like any artist page you open. If Spotify asks Banana to slow down, Banana asks for nothing more for these shelves for about five minutes, or longer if Spotify says so (up to an hour), and then goes on by itself. **Try again** asks sooner, but not before the time Spotify gave. If Spotify refuses the sign-in, Banana asks for no more pages for these shelves until you choose **Try again**, sign in again or restart Banana. The shelves have no switch of their own. They stop when you hide your Spotify library, disconnect Spotify or turn the add-on off. The pages, and the list of played songs the shelves are based on, stay in memory and are gone when you quit.

Banana can show your Spotify library. This is on when you connect Spotify in a version that has it. If you connected before that, it stays off until you press **Show my Spotify library**. The same choice turns on the **More from** shelves above. You can turn it off again in the menu on the Spotify row in Settings, under Accounts. Banana remembers the choice as a yes or no in `prefs.json`.

While it is on and the installed add-on supports it, the add-on asks Spotify for these parts of your account's library:

- your liked songs when you open Liked songs or Home, which is also the page Banana starts on, about 30 at a time. Home reads only the first of them, once each time you start Banana or sign in, and Liked songs uses the same ones. It asks for more when you choose **Show more**, or the rest of them, up to 1,200, when you press **Play all** or **Shuffle** or play one of them
- the list of your playlists each time the add-on signs in, which is usually every time Banana starts. It covers the ones you made and the ones you follow, private ones too, up to 300, so they can show in the sidebar
- the songs of a playlist when you open it, 50 at a time, and more when you choose **Show more songs**, or the rest of the playlist, up to 2,000 songs, when you press **Play** or **Shuffle** or play one of its songs
- the first songs, up to 50, of a playlist that comes without a picture, so Banana can show the first song's cover for it. Banana reads these on its own, but only for playlists on Home or in the part of the sidebar you can see. It reads one playlist at a time, and no more than 40 each time the add-on signs in or you turn this on. If Spotify asks Banana to slow down or refuses the sign-in, Banana reads no more of them until the next time

The add-on sends these requests with your Spotify sign-in to Spotify's own servers. Banana only reads these lists. The lists stay in memory while Banana runs, are not written to Banana's files or the page's web storage, and are kept apart from the likes and playlists you make in Banana. They disappear when you turn this off, disconnect, sign in to another account, turn the add-on off or quit. Songs already in Up next stay there until you clear it or quit. Banana downloads the pictures of the songs and playlists from `i.scdn.co`, as for other results.

### Spotify Soloist

Spotify refuses to play songs for some accounts through the add-on. For those, Banana can play them through **Spotify Soloist**, Spotify's own player. You download it from Spotify yourself. Banana never ships or downloads it, and uses it only after you have set it up. **Use Soloist** in Settings, under Accounts, is on by default and does nothing until then.

- Banana takes `soloist.exe` from the zip you choose, checks that Spotify signed it, and keeps a copy in `Soloist\` in its data folder.
- You make your own key on Spotify's developer pages, which open in your browser. Banana passes the key to Soloist once, and Soloist saves it in that folder. Banana does not write it to its settings or logs.
- You pair Soloist from the Spotify app on the same network, under the device name **Banana**. Soloist keeps that session in the folder.
- While Soloist runs, it talks to Spotify itself. Spotify receives what a Spotify player sends, such as your IP address, your key, your account and the songs you play, under Spotify's own policies.
- Banana controls it through a connection on your PC only (`127.0.0.1`). Soloist sets no password on that connection. While it runs, another program on your PC, or a web page that finds the port, could control Spotify playback and see what is playing and what is in your queue. It cannot read your key or password that way.
- Once you have set it up, Soloist starts when you play a Spotify song and stops after 30 minutes with no song playing on it, paused time included, or when you quit Banana. If it doesn't start, Banana tries the add-on. It also runs for a moment to read its date and save your key, and while you pair it. Turning **Use Soloist** off stops it.
- To remove it all, choose **Remove** under **Use Soloist** in Settings, under Accounts. That stops Soloist and deletes the `Soloist\` folder: the program, your key, the pairing, the cache and Banana's settings for it. If Banana says it couldn't, choose **Remove** again.
- **Use Soloist** is shown only while the Spotify add-on is installed. Uninstalling the add-on also stops Soloist and deletes that folder, as **Remove** does. Updating or reinstalling the add-on, or turning it off, does not. If a file can't be deleted, Banana says so in Settings, keeps a **Remove** button and tries again when it next starts. Your **Use Soloist** choice is kept.
- Removing it from your PC does not cancel your key at Spotify. The zip you downloaded stays where you saved it until you delete it.

### Discord

The Discord switch is optional and off by default. It works only in a build that includes a Discord application ID; otherwise Settings shows it as unavailable.

When the switch is on and Discord is running on the same PC, Banana sends the current song to the Discord app through Discord's local named pipe. The information is the song title, artist, album, whether it is playing or paused, and the playback position and length used to draw a time bar. Depending on your choices under Settings > Integrations, it also includes the public web address of the album cover or artist picture at Apple or SoundCloud, which Discord then downloads, the address of Banana's logo on GitHub, and buttons that link to Banana's page and to the song's public page or a search for its title and artist. When nothing is playing, or you turn the switch off, Banana clears the activity.

**Live lyrics** is a further switch, off by default. With it on, lines from timed lyrics of the song playing appear on your Discord profile, where others who can see your activity can read them. If **Find lyrics online** is also on, a song that has no lyrics of its own is then looked up on LRCLIB while it plays, even with lyrics closed in Banana and even when Discord is not running.

Discord receives that information on your PC and may share it according to your Discord activity settings and Discord's privacy policy. Banana does not control what Discord does with it. Turning the switch off stops further updates.

### Microsoft Edge WebView2

Banana displays its interface, the SoundCloud widget and the SoundCloud sign-in window using the Microsoft Edge WebView2 Runtime, which is part of Microsoft's software. The interface runs in InPrivate mode, and so does the SoundCloud widget while the output device is the Windows default (see SoundCloud above). The sign-in window uses a separate temporary profile. Banana leaves Microsoft Defender SmartScreen on in the SoundCloud sign-in window and its popups, so Microsoft may receive the addresses of pages opened there to check them. Microsoft's runtime is Microsoft software and may handle its own updates or diagnostics under Microsoft's privacy statement. If the runtime is missing, Banana's Windows installer runs Microsoft's own installer, which downloads it from Microsoft.

### Apple Music

The Apple Music integration is on. When the helper is installed next to the app, Banana starts it only if you may be signed in, if a sign out still has to be finished, or when you press Sign in; without the helper, the Apple side reports that it is not installed. The helper is a hidden Electron window that loads Apple's MusicKit JS and talks to Apple's music hosts. It uses the developer token that Apple's own web player sends to visitors. If that token is missing, refused or too slow to fetch, a build with a [backup token server](#backup-token-server) asks that server next. A token stored in Windows Credential Manager, if one was saved, comes last.

Each time the helper starts, it loads Apple's music page and MusicKit and tests that web player token with Apple. Banana remembers in `prefs.json`, as a yes or no, whether somebody may be signed in. If an earlier version of Banana already started the helper, that is not known yet, so Banana starts the helper to find out. Once it knows that nobody is signed in, it does not start the helper until you press Sign in, and until then contacts neither Apple nor Google for it. [Artist art](#apple-music-artist-art), if you turn it on, asks Apple without the helper. If Apple ends your sign-in, Banana still starts the helper at each start, because the sign-in may still be there. To stop that, sign in and then sign out in Banana. Apple receives normal request information for these requests, such as your IP address and client details. The helper can also contact Google's Widevine component updater to download or update the playback component.

When you search, browse, sign in to Apple Music, like an Apple Music song or play, Banana sends Apple the details needed for that request, including any Apple authorization, storefront, search terms, item IDs and page offsets. A search also asks Apple for the line of the lyrics that matched it, which Banana shows with the result and does not save. Banana downloads Apple's pictures from Apple's `mzstatic.com` servers and keeps them in memory. Opening an Apple Music artist page that has a moving header also downloads a video playlist and clip from `mvod.itunes.apple.com`, which are dropped when you leave the page. If **Reduce animations** is on when you open the page, Banana asks only for the still picture. Apple handles your Apple Music account and its data under its own privacy policy and Apple Music notice.

While you are signed in, Banana also sends Apple the IDs of any Apple Music songs among the next two in Up next, to check that they can play, even if you then skip them. It tries a failed check up to two more times. If Apple does not have a song under its ID, Banana asks Apple for its new ID, and can then ask whether up to three other countries have the song. Signing out of Apple Music stops these checks. In the last 30 seconds of an Apple Music song, Apple's player also gets the Apple Music song that follows it and can start loading it, even if you then skip or remove that song.

When you play a station from Apple Music Home, Banana sends Apple the station's ID and gets its next ten songs. It asks again each time three or fewer of them are left in Up next, for as long as the station plays and Repeat is off. Apple can count these songs as handed out by that station, also the ones you don't hear. When Home shows a shelf that is named after an artist, Banana also asks Apple for that artist's name and picture by ID.

While you are signed in, opening Liked songs or the songs of your Apple Music library reads the songs in your Apple Music Favorite Songs playlist, so that Banana can show which songs are favorites. Banana can read them again after you like or unlike a song. To find that playlist, Banana reads the list of your library playlists. When you open your library songs, on the Library page or in Liked songs, Banana reads those too, and more of them as you scroll. Banana keeps these songs in memory. Reading them changes nothing in your Apple Music account.

While Apple Music is connected, liking an Apple Music song in Banana also adds it to the favorites of your Apple Music account. Banana sends the song's catalogue ID, only when you like it and only for that song. If Apple's answer does not come, Banana asks Apple once whether the song is in your favorites. Likes you made before are not sent. When you unlike an Apple Music song in Banana, Banana also asks Apple to remove it from those favorites, in the same way: only on your click, only that song, and with one look afterwards if no answer comes. A filled heart can also stand for a favorite you added in Apple Music itself; unliking that song removes it too. Undoing a like of several songs changes only Banana. Signing out, restarting or losing Banana's data removes nothing from your Apple Music account.

Banana can also add Apple Music songs to a playlist in your Apple Music library, make a new playlist there, remove a song from a playlist, change the order of a playlist, rename or delete a playlist, save songs or albums to that library, and add albums, playlists and artists to your Apple Music favorites. An artist is added when you click Follow on the artist's Apple Music page, and removed from your Apple Music favorites when you click it again to unfollow. Banana can also remove an album or a playlist that you added to your favorites with it since you connected. Banana does all this only when you choose it, and sends Apple the catalogue IDs, the library ID of a song you remove from a playlist, the playlist's ID and the name you typed for a new playlist. If Apple's answer to an addition does not come, Banana reads that playlist once to see whether the songs are at its end. Before a rename Banana reads that playlist's description and visibility and sends them back unchanged with the new name. Apple takes a new order only as the whole list, so before one Banana reads everything that playlist holds and sends the library IDs back in the new order. If the playlist is no longer the one Banana shows, it sends nothing. Deleting a playlist asks you first and cannot be undone. Banana cannot remove songs and albums from your Apple Music library yet; do that in Apple Music.

#### Apple Music artist art

Spotify and SoundCloud artist pages can show the video, logo and banner that Apple Music has for the same artist. This is off until you say yes, on the first such page or with **Apple Music artist art** in Settings under Integrations, and it works without an Apple Music account.

- **What goes to Apple.** When you open a Spotify artist page, or the page of an artist SoundCloud has verified, Banana sends Apple the artist's name to look the artist up in Apple Music's catalogue. The songs on the page stay on your PC: Banana only compares them with Apple's, to make sure it found the same artist. Apple sees your IP address and ordinary request details.
- **How Banana asks.** It reads Apple's web player page on `music.apple.com` and its scripts for the token Apple's web player uses, the first time an artist page needs it after Banana starts, and again only when that token is about to run out, no longer works or couldn't be read. It sends no sign-in and no cookies, and starts neither the Apple Music helper nor MusicKit. It asks `amp-api.music.apple.com` as Apple's web player does, then downloads the pictures from `mzstatic.com` and a video from `mvod.itunes.apple.com`. With **Reduce animations** on, it downloads only the still picture.
- **What stays.** The token, Apple's answers, the pictures and the video stay in memory, never on disk or in the log. They go when you close Banana, and the answers also go when you turn this off.
- **How to stop it.** Turn **Apple Music artist art** off in Settings under Integrations. Banana then asks Apple nothing more for it.

A separate command-line tool, `banana-musickit-token`, lets a developer store an Apple developer token in Windows Credential Manager. Running it with `--remove` deletes the token. The Apple helper uses a stored token only when neither Apple's web player nor a [backup token server](#backup-token-server) gives it a token it can use.

#### Backup token server

This part applies only to builds that were given the address of a backup token server. Installers published by the Banana project have one: a small server that the Banana maintainer runs on Cloudflare. In any other build, the server is run by whoever its maker chose. A build made from this source without that setting contacts no such server.

In a build with an address, Banana asks the server for a short-lived Apple Music developer token only when the helper starts or reloads its player and the web player token is missing, refused or too slow to fetch. If the server has no token to give, the helper uses the one stored in Windows Credential Manager, if there is one. The request carries no account, library or listening information. Cloudflare and the server receive your IP address and ordinary request details. To limit how often it can be asked, the maintainer's server passes your IPv4 address, or the first half of your IPv6 address, to Cloudflare's rate limiter, which counts requests by it. The server's own code writes no log and saves no addresses. How long Cloudflare keeps the counter and its other data about the request is up to Cloudflare and its own privacy policy. Banana then tests the token with Apple. The token stays in memory. Apple Music files a sign-in made with this token apart from your usual one, so you are asked to sign in once, and Sign out clears both.

### Certificate checks

When Banana downloads something itself, such as a cover, online lyrics or an add-on, or connects to bananatunes.com for a [Mash](#mash) over the internet, or when the SoundCloud or Spotify add-on connects to its service, Windows checks the certificate of that site. For this, Windows may ask the company that issued the certificate, such as Google, DigiCert, Sectigo, Amazon or Apple, whether it is still valid. That request can go over plain HTTP. The company sees your IP address and which certificate or list was asked for.

### Links you open

Banana opens some links in your default browser, such as a SoundCloud page, a song page, an add-on homepage or an add-on sign-in link. Those sites receive normal browser request data under their own policies.

## Sign-ins and accounts

- **Banana:** optional. You sign in on the Banana website in your browser, and Banana keeps only a key for this PC in Windows Credential Manager, as described in [Banana account](#banana-account).
- **SoundCloud:** Public links play through SoundCloud's widget. If you connect the verified add-on, Banana keeps the accepted session in Windows Credential Manager for later sign-in. The add-on uses it to read your likes, playlists and followed artists, as described above.
- **Spotify:** only through the optional Spotify add-on, with the sign-in in your browser as described above. The add-on holds any sign-in it stores, and uses it to read your liked songs and playlists if you let Banana show your Spotify library, as described above.
- **Spotify Soloist:** only if you set it up, with your own key and a pairing that Soloist keeps on your PC, as described above.
- **Apple Music:** when the helper is installed and you sign in, Banana starts it and loads Apple's MusicKit. Signing in uses Apple's authorization flow, and the helper keeps that browser session in `%LOCALAPPDATA%\Banana\apple-player`. Signing out clears the helper's cookies and local storage. A developer token stored with `banana-musickit-token` lives in Windows Credential Manager until it is removed with `--remove` or deleted there.
- **Other add-ons:** an add-on may offer its own Connect button. Banana passes the request and shows the status the add-on reports; the add-on handles the sign-in and keeps any credentials in its own sandbox folder.
- **GitHub:** no sign-in. Add-on downloads and the update checks for Banana and its add-ons send no GitHub account token.

## What Banana does not do

- No contact with a server of the Banana project except the [backup token server](#backup-token-server) and the Banana website, if you sign in to a [Banana account](#banana-account) or use [Mash](#mash) over the internet. No analytics, tracking pixels, advertising or crash uploads.
- No upload of your music files, library or playlists to the Banana project. Songs you play and like go there only with a Banana account and Sync on.
- No online lookup for covers of your local files. Banana uses cover art inside your files or image files in your music folders, as shown in Settings.
- No selling or renting of personal information.

## Your rights

Depending on where you live, you may have rights over personal data about you. These can include asking for access, correction, deletion, a copy, information about who it is shared with, and the ability to withdraw consent or object to certain uses. In Brazil, the LGPD (Law 13.709/2018) gives people rights such as confirmation of processing, access, correction, anonymization, blocking or deletion of unnecessary or excessive data, portability where applicable, deletion of data processed with consent, information about sharing, and the right to petition the ANPD.

This policy does not claim that Banana or the Banana project complies with the LGPD or any other privacy law. Banana runs on your device, and a Banana account is optional. Without one, the only servers of the Banana project that Banana contacts are the [backup token server](#backup-token-server) and, when you use [Mash](#mash) over the internet, the Banana website. Both use your IP address to limit requests. With one, the Banana website also holds your profile and the plays and likes Banana sent, and you can download or delete them there. Most information Banana uses is on your own PC and under your control, so you can use the steps above to reach, correct or delete it. Some information is held by other services, and requests about it should go to those services. For a privacy request, email support@bananatunes.com. For bug reports, use the GitHub Issues page linked below. Issues are public, so do not post private information there.

## Other services' policies

These links open the privacy policies of the services named in this policy. They are provided for convenience and are not part of this policy.

- [Apple Privacy Policy](https://www.apple.com/legal/privacy/)
- [Apple Music and Privacy](https://www.apple.com/legal/privacy/data/en/apple-music/)
- [SoundCloud Privacy Policy](https://soundcloud.com/pages/privacy)
- [Spotify Privacy Policy](https://www.spotify.com/legal/privacy-policy/)
- [GitHub Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)
- [Discord Privacy Policy](https://discord.com/privacy)
- [Cloudflare Privacy Policy](https://www.cloudflare.com/privacypolicy/)
- [Last.fm Privacy Policy](https://www.last.fm/legal/privacy)
- [Discloud Terms and Privacy Policy](https://discloud.com/legal)
- [Proton Privacy Policy](https://proton.me/legal/privacy)
- [LRCLIB](https://lrclib.net), the lyrics service's own website
- [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement)

## Changes to this policy

Banana is early software, so its data practices can change as features change. Material changes to what Banana already does with your information will be posted in this repository at least 30 days before they take effect. The notice will appear in this file with a new date at the top and in the README or release notes. From January 25, 2027, a new optional feature that does nothing until you set it up is described in this file on the day it comes out, with a new date at the top and a note in the release notes. The public code and its commit history show what each version does.

## Contact

For privacy requests, email support@bananatunes.com. See Privacy emails above for how those messages are handled.

For bug reports, use the Banana GitHub Issues page: [https://github.com/banana-music/banana/issues](https://github.com/banana-music/banana/issues)

Issues are public. Do not include personal information such as your email address, account details or private file paths.
