# Windows installer

`tools/windows/package.ps1` builds Banana and packs it into one file, `target\installer\Banana-Setup-<version>.exe`. The script doesn't publish, upload or tag anything. The owner decides on each public release. The decision for the first one is in [FEASIBILITY-AND-RIGHTS.md](FEASIBILITY-AND-RIGHTS.md#what-can-proceed).

```
powershell -ExecutionPolicy Bypass -File tools\windows\package.ps1 -NoTokenServer
```

That is a test build without the [backup token server](#the-backup-token-server). A release needs its address.

Run it from a checkout with no uncommitted changes. You need Git, Rust with the MSVC tools, Node.js 22 and internet access. The script downloads the rest into `target\` and checks it: Inno Setup against a pinned hash, castLabs Electron and `rcedit` against the pins in `apps/apple-player/lib/pins.js`, and Microsoft's WebView2 bootstrapper by its Microsoft signature. If the build should offer Discord status, set `BANANA_DISCORD_CLIENT_ID` first.

## The backup token server

A release needs the address of the [backup token server](../apps/apple-token-server/README.md), or Apple Music stops for everyone when Apple's web player token does. The address alone isn't enough: until the server has its Apple key, it has no token to give, and `/v1/status` on it says what is missing.

```
$env:BANANA_APPLE_TOKEN_SERVER = 'https://tokens.example.com'
```

The script stops without an address, or on one the helper would ignore, and prints the one it built in. `-NoTokenServer` makes a build without the backup. The address isn't a secret, and the private key never comes near the build. Use a name on a domain you own, because an installed Banana keeps the address it was built with ([apple-music.md](apple-music.md#the-backup-token-server)).

The version is set only in `[workspace.package]` in `Cargo.toml`. Settings, the file properties of `BananaMusic.exe`, the installer and the uninstall entry all read it from there.

## Keeping other accounts out of the build

Cargo's downloads go to a new folder on the system drive that only your account can open. The script deletes it afterwards. To keep the downloads for the next build, pass `-CargoHome <folder>`; if that folder is missing, the script creates it with the same protection. If it already exists, make sure no other account can write to it, because whatever is in there can end up in the installer. The same goes for the checkout.

npm and Cargo also use a `node_modules` or a `.cargo\config` that they find in a folder above the one they work in. The script stops if there is one above the checkout or above your user profile. It looks before the helper setup, before the build and again before it collects the licences. A folder that appears while one of those steps is running goes unnoticed, and the script doesn't check inside your own profile.

## What the installer does

- It installs for the current user in `%LOCALAPPDATA%\Programs\Banana` and never asks for administrator rights.
- It adds Banana to the Start menu and to the installed apps list. A desktop shortcut is optional.
- If the WebView2 runtime is missing, it runs Microsoft's bootstrapper, which downloads the runtime for this user. If that fails, setup stops and says why.
- A newer installer closes a running Banana and replaces the program ([its name](#the-programs-name) changed after 0.1.0). It leaves `%LOCALAPPDATA%\Banana` and the saved sign-ins alone, so everything Banana has saved stays.
- An older installer asks before it replaces a newer Banana, and stops unless you choose to go on. A silent install can't ask, so it changes nothing and ends with exit code 1.
- The page with the Install button links the [Terms of Service](../TERMS.md) and the [Privacy Policy](../PRIVACY.md) on GitHub. Settings, System has the same two links.
- Uninstalling closes Banana, then removes the program and its **Open Banana when Windows starts** entry. When the `banana-music://` link entry still opens this Banana, that goes too. The listener's data stays. [PRIVACY.md](../PRIVACY.md#how-to-delete-this-information) lists how to delete it.

Banana has no automatic updater. It only says when a newer version is out: at launch (unless the switch in Settings is off) and on **Check now** it asks for the newest release of `banana-music/banana`, compares versions and offers to open the release page.

For a release to be noticed, two things must agree. `version` in `[workspace.package]` of `Cargo.toml` is the number the installer and Settings show, and the release's tag must be `v` and that same number, such as `v0.2.0` (two to four numbers with dots, nothing after them). Publish it as a full release: drafts and pre-releases are ignored.

## The program's name

Cargo builds `target\release\banana.exe` with the features `accounts` and `listen-together`, and `package.ps1` refuses a program that lacks either one. The installer puts it in as `BananaMusic.exe`. Discord's public list of the games it detects has a game called Banana as `banana/banana.exe`, a folder and a file name, and Discord compares that with the end of a program's path. Installed as `Banana\banana.exe`, as 0.1.0 was, Banana showed up as that game whenever its own status was empty. A development build in `target\release` doesn't match, but `banana.exe` copied into a folder named Banana does.

Setup over 0.1.0 closes the running copy, removes `banana.exe` and makes its shortcuts again. Whatever else opened `banana.exe` in the same folder now opens the new file: the **Open Banana when Windows starts** entry, a taskbar or Start pin, and shortcuts on the desktop or in the Start menu. The Windows Volume mixer saves volume and output device per program path, so Banana's go back to the defaults there once.

Before you rename the program again, look for the new name in `https://discord.com/api/v9/applications/detectable` (the `executables` of each entry with `"os": "win32"`), and have `banana.iss` move the old name the way it does with `OldProgram`.

## The Apple helper

The installer puts the helper in `apple-player\` beside `BananaMusic.exe`. `scripts/stage.mjs` copies the Electron build, compares it with the pinned manifest and adds only the files the helper loads. It refuses anything named like MusicKit JS or the Widevine component, because the helper gets those from Apple and Google while it runs.

The packaged copy of `electron.exe` is then renamed to `BananaMusicPlayer.exe` and gets the name "Banana Music Player" and Banana's icon, because Task Manager and Windows' own messages read them from the file. `stage.mjs brand` does this with Electron's `rcedit` and only accepts the pinned `electron.exe`. Electron's version and copyright lines stay in the file. The development copy keeps its name.

Volume and mute from the Windows Volume mixer are saved per program path, so they start at 100 % once after an update from a version that still had `electron.exe`.

Before it compiles Banana, `package.ps1` writes the SHA-256 of every helper file to a list that becomes part of `BananaMusic.exe`. Banana compares the folder with that list before the helper starts (`crates/banana-apple/src/integrity.rs`) and keeps the files open until it quits, so nothing can change them. When the helper starts again, Banana only looks for added files. If a file is missing, changed or added, the helper doesn't start and the Apple Music row in Settings > Accounts says that the player isn't installed and to install Banana again. That repairs it. Retry checks the files again.

A release build made without `package.ps1` has no list and refuses a helper placed next to it. Debug builds with `apple-dev` use the development copy and skip this check.

The check finds a damaged install, a half-finished update or a swapped helper. It can't stop malware that already runs as the same user, because that can replace `BananaMusic.exe` too.

## The update file

Banana's **Update** button installs a release only with its signed update file. After the draft release has `Banana-Setup-<version>.exe` and its tag is pushed, run `gh workflow run sign-update.yml --ref v<version>` and approve it. The workflow takes the installer from the draft, writes `banana-update.json` (version, file name, size and SHA-256) from that file, signs it with the update key in the `release-sign` environment, and adds `banana-update.json` and `banana-update.json.sig` to the draft. The key never leaves that environment. `sign-update.mjs` stops when `BANANA_UPDATE_PUBLIC_KEY` isn't the key in `self_update.rs` at the tag, because a release signed with another key could never update. Download both from the draft and compare the size and SHA-256 with the tested installer before publishing. A release without them still installs by hand: the button then offers the release page.

The button downloads the installer into a new folder in `%TEMP%\banana-update`. About 10 seconds after its page has loaded, Banana deletes the installers there that are for its own version or an older one. A newer one belongs to an update that didn't finish: it stays until the next press of **Update**, which deletes it and downloads the installer again.

The update key is not the add-on key. Its public half is `UPDATE_PUBLIC_KEY` in `crates/banana-desktop/src/self_update.rs`, and changing it means a Banana that everyone installs by hand. The `update-test` feature swaps in a test key and a stand-in release folder for test copies; `package.ps1` refuses to build with it.

## Signing

There are two signatures, and the script has an option for each. A release needs the EVS signature. The owner decided to release without a paid code-signing certificate, so Windows warns about an unknown publisher and the README explains what to do.

| Signature | Option | Without it |
|---|---|---|
| Code signature on `BananaMusic.exe`, the helper, setup and the uninstaller | `-SignCommand 'signtool sign /fd sha256 /tr <timestamp address> /td sha256 $f'` | Windows SmartScreen warns about an unknown publisher |
| castLabs EVS signature on the helper | `-EvsSign`, with `castlabs-evs` installed and an EVS account signed in | Apple refuses the licence for full songs. Search, library and sign-in don't need it |

An EVS signature is a small file, `BananaMusicPlayer.exe.sig`, that fits one exact `BananaMusicPlayer.exe`. The same Electron build, `rcedit` and icon gave the same file twice on one PC, so a signature can be used again: pass it with `-VmpSignature <path>`. Compare the SHA-256 of the program with the one that was signed first. You can't combine `-VmpSignature` with `-SignCommand`, because a code signature changes the program. A new Electron version, icon or name changes it too, and so a signature made for `electron.exe` no longer fits. The script can't tell whether the signature is valid, so play a full Apple song to find out. Keep the file out of Git and out of `node_modules`, where `verify-dist` reports it as an extra file.

The script signs in a fixed order. The helper gets its name and icon first, then its code signature, then its EVS signature. Then the script writes the hash list, builds Banana, signs `BananaMusic.exe` and packs setup.

## Testing an installer

`-AppName "Banana Test"` changes the folder under `Programs`, the shortcuts, the uninstall entry and the file name. The program inside stays the same: it still uses the normal data folder and closes itself if another Banana is running. On a PC where you use Banana, test in Windows Sandbox, or with a build whose window class, instance name and data folder are renamed.

## The checksum file

The README tells people to compare the download with `SHA256SUMS.txt`, and `package.ps1` doesn't make that file. Write it from the installer you are about to publish, then add both to the release:

```
$setup = Get-Item target\installer\Banana-Setup-0.2.0.exe
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
Set-Content "$($setup.DirectoryName)\SHA256SUMS.txt" "$hash  $($setup.Name)`n" -Encoding ascii -NoNewline
```

Before you publish, download the installer from the draft release and compare its hash with the file. If the installer is built again, write a new checksum file.

## Licence texts

`package.ps1` includes the licence texts of every crate linked into `BananaMusic.exe`. If a new crate ships without one, the script stops and names it. Add the text to `tools/windows/licenses/` and to `EXTRA` in `licenses.mjs`.
