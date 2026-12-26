# macOS app

`tools/macos/package.sh` builds Banana and packs it into `target/macos/Banana.app`. With `--dmg` it also makes the disk image that people install Banana from. Like the script for the [Windows installer](windows-installer.md), it doesn't publish, upload or tag anything.

The app is only for Macs with Apple silicon, from macOS 15 on. The script needs such a Mac too, and it refuses a program that isn't for Apple silicon alone, also one from `--binary`.

Banana doesn't run on macOS yet: outside Windows the program prints a message and closes. Until it does, `--binary` is there to try the script with another program.

```
sh tools/macos/package.sh
sh tools/macos/package.sh --dmg
sh tools/macos/package.sh --binary <program> --out <folder>
```

You need a Mac with Apple's Command Line Tools (`xcode-select --install`). Building Banana also needs Rust, CMake and Node.js 22.

- `--binary <program>` packs a finished program instead of building Banana.
- `--out <folder>` puts `Banana.app` there instead of in `target/macos`.
- `--dmg` also makes the [disk image](#the-disk-image), next to `Banana.app`.
- `BANANA_SIGN_IDENTITY`, an environment variable, names the certificate to sign with. Without it the app gets a [temporary signature](#the-temporary-signature).

## What goes into the app

- The version comes from `[workspace.package]` in `Cargo.toml`.
- The legal files are the same five as in the Windows installer. One of them has the [licence texts](#licence-texts) of every crate.
- The names of Banana's inner functions stay out of the app, so a macOS crash report names fewer of them. `target/release/banana` still has them.
- Banana accounts and Listen together stay out of public builds. The script refuses a program that has either of them, also one from `--binary`.
- macOS remembers what a listener allowed under the identifier `io.github.banana-music.banana`. Don't change it after a release. macOS would see another app and ask for everything again.
- macOS can ask before Banana reads the Desktop, Documents, Downloads, an external or network drive or a cloud folder. `Info.plist` has the sentence it shows for each of them. Don't add one for something Banana doesn't use.
- Leave `NSSupportsSuddenTermination` out of `Info.plist`. With it, macOS may end Banana without a word, before its last save.

## The disk image

With `--dmg` the script makes `Banana-<version>-arm64.dmg`.

- The disk is called Banana. It has `Banana.app` and a link to Applications.
- It is compressed and read-only (UDZO, with an APFS disk inside).
- The script checks the finished image before it replaces the old one. If a step fails, the old app and the old image stay.
- Without `--dmg`, an image from an earlier run stays too, with the older app in it.
- The window has no picture, and the Finder places the two icons. The usual way to arrange them controls the Finder, and macOS asks the person at the Mac to allow that.
- `--binary` works with `--dmg`, to try the script. The warnings are the same: don't share that image.

macOS fills the image as a hidden disk and closes it again, so nothing shows on the screen.

## Installing Banana from the disk image

1. Open the `.dmg` file.
2. Drag Banana onto Applications. For an update, quit Banana first and let the Finder replace the old one.
3. Eject the Banana disk. The `.dmg` file can go to the Trash.
4. Open Banana from Applications. macOS blocks a downloaded copy the first time. Click **Done**, not Move to Trash. Then open System Settings, Privacy & Security, scroll down, click **Open Anyway** and confirm. If macOS already blocks the `.dmg` file in step 1, allow it the same way. [The temporary signature](#the-temporary-signature) says why.

## The checksum file

People compare the download with `SHA256SUMS.txt` in the release, [as on Windows](windows-installer.md#the-checksum-file). The file has one line for each download. `package.sh` doesn't write it. This prints the line of the disk image:

```
cd target/macos
shasum -a 256 Banana-0.1.0-arm64.dmg
```

Add the line to `SHA256SUMS.txt`. Every run makes a different image, even from the same app, so do it again after each run. Before you publish, download the image from the draft release and run `shasum` on that copy too.

## The temporary signature

Without a certificate, the script signs the app with no name behind the signature (`codesign --sign -`, also called ad hoc). That is enough on the Mac that built it. It has two effects:

- The signature fits only this one build. After the next build, macOS can't tell that it is the same app and asks for the folders again ([Apple's explanation](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)).
- Another Mac blocks a downloaded copy, because macOS can't tell who made it and Apple hasn't checked it. The owner of that Mac can still allow it: try to open the app, then click **Open Anyway** in System Settings, Privacy & Security, and confirm ([Apple's steps](https://support.apple.com/en-us/102445)). Apple advises this only for an app from a source you trust. You can ask macOS without opening anything: `spctl --assess -vv Banana.app` answers `rejected`.

To avoid that block, the app needs a Developer ID certificate and [Apple's check](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution), called notarization. With `BANANA_SIGN_IDENTITY="Developer ID Application: <name> (<team>)"` the script adds the two things the check asks of a signature, the hardened runtime and a secure timestamp. It signs the disk image too, and sends neither of them to Apple. Nobody has tried this with a real certificate yet.

## Licence texts

`package.sh` collects the licence texts of every crate linked into Banana in `THIRD-PARTY-LICENSES.txt`. If a new crate ships without one, the script stops and names it. Add the text to `tools/macos/licenses/` and to `EXTRA` in `tools/macos/licenses.mjs`.

The script can't tell which crates are in a program that comes with `--binary`. It warns and makes the app without this file. Don't share that app.

## Removing the app

1. Quit Banana.
2. To make macOS forget which folders you allowed, run `tccutil reset All io.github.banana-music.banana`.
3. Drag `Banana.app` to the Trash.

What Banana has saved for the listener is not in the app, so it stays.

## Missing before a release

- A try on other Macs: download the disk image, install Banana and allow it, on macOS 15 and on the latest macOS. macOS may block the unsigned image too.
- The Apple Music helper. The script doesn't pack it.
