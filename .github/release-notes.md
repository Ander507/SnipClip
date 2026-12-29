## What's new in {{version}}

{{changes}}

Every version: [CHANGELOG.md](https://github.com/Ander507/SnipClip/blob/master/CHANGELOG.md).

### Installation (pick one)

1. **`.msi`**: Windows Installer package. Try this first if SmartScreen or your antivirus complains
2. **Portable `.zip`**: unzip and run `SnipClip.exe`, no installer
3. **`-setup.exe`**: classic setup, fine for most people

Windows only for now. WebView2 is required, which most Windows 10 and 11 PCs already have.

### Antivirus and SmartScreen

SnipClip is open source, but these files are **not code-signed**. It watches the clipboard, registers global hotkeys and captures the screen, which antivirus programs sometimes mistake for something harmful.

- SmartScreen: **More info**, then **Run anyway**. Or build it yourself with `npm run tauri build`.
- The files are not packed with UPX or anything similar.
- Compare what you downloaded with the checksums below.
