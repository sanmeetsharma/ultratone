# Ultratone 2.2.3

Ultratone is a native Windows visualizer built in Rust with Direct2D, DirectWrite, WASAPI, and Windows Media Session controls. It installs as a lightweight desktop app on 64-bit Windows 11.

## Use Ultratone

Run **Ultratone-Setup-<version>.exe** to install the native Rust app into **%LOCALAPPDATA%\Programs\Ultratone**, register **Ultratone** in the Start Menu and Windows Installed apps (cleaning up any older Electron 1.x installation in place), and open **Ultratone**. It opens full-screen over the taskbar. Use **Settings** or **Esc** to choose a template, switch Record’s wallpaper, select the audio source, or toggle hardware acceleration. Use **Back to scene** or **Esc** to close Settings. **Alt+Tab** returns to other apps and **Alt+F4** closes Ultratone.

Move the pointer to reveal the Settings shortcut, Record’s player, and any lyrics status message. They fade after five seconds of pointer inactivity. Use **Exit** in Settings to close Ultratone.

Record lets you switch in **Settings** between three built-in animated backdrops—**The Slow Rush** (artwork by Neil Krug with sand flow and pulsing highlights), **Currents** (looping 3D chrome and wave animation), and **Liquid Glass** (the playing track’s dynamic album cover or Spotify Canvas blurred with liquid glass refraction and clarity splashes)—or choose **Custom** to pick your own picture (PNG, JPEG, WebP, GIF) or looping video (MP4, M4V, MOV, WMV, MKV, WebM, AVI, or animated GIF). The frame lighting and center disc share the same bass trigger.

Ultratone checks GitHub Releases at startup. Open **Settings** to check again or choose **Install update** when it offers a newer build. The app verifies the download checksum, runs the new installer silently, and reopens with your saved settings. To upgrade from an older portable build manually, run the new **Ultratone-Setup-<version>.exe** installer.

Hardware acceleration is on for new installations. The toggle takes effect immediately. GPU rendering falls back to software when a hardware target is unavailable.

**Spotify** is the default audio source and captures the Windows desktop client. Choose **Chrome**, **Edge**, or **Firefox** for YouTube or other media in that browser. **System audio** captures the default output device. The selected browser source includes audio from all its tabs. Playback metadata, timing, and artwork come from the Windows session exposed by the player.

The bars and lighting follow the balance of bass, mids, and treble in the captured music. Changing playback volume preserves that balance. The lights ease back to their idle state when the captured signal fades into silence.

| Template | What to check |
| --- | --- |
| 1. Record | The center cover and edges pulse with bass. Click the large cover disc in the bottom-left corner to play or pause. The four upcoming tracks appear in a fixed list beside it. |
| 2. Timeline | Multi-line connected word-sync timeline with glowing playhead, S-curves, spectrum nodes, and liquid glass clarity splashes over the dynamic album cover. |
| 3. Constellation | Fullscreen word-by-word stars linked into growing constellations with liquid glass splashes, ambient border glow, and drifting starlight. |

**Sample** fills all three scenes with built-in artwork, a synthetic spectrum, original timed words, and a demonstration queue. During playback, Ultratone checks local word-synced files first, then queries open word- and syllable-level catalogs via **Constelyric** multi-source engines ([lrc.red](https://lrc.red), BiniLyrics, [LyricsPlus](https://github.com/ibratabian17/LyricsPlus), KuGou, BetterLyrics, and optional Musixmatch), [LRCLIB](https://lrclib.net/docs), and [Unison](https://unison.betterlyrics.org/) (set **ULTRATONE_LYRICSPLUS_URL** for a self-hosted LyricsPlus server, or **ULTRATONE_MUSIXMATCH_KEY** / **MUSIXMATCH_API_KEY** for Musixmatch). A matching LRC, TTML, or Lyricsfile YAML in **%LOCALAPPDATA%\Ultratone\Lyrics** can override any track locally. Name it after the song or use **Artist - Title**. Word animations follow the supplied timestamps. For line-timed lyrics, Ultratone divides each line across its words and displays an estimated-timing label with the transient UI. Connection errors appear on the scene and Ultratone retries automatically.

Template 1 reads **Next up** from Spotify's Windows desktop Queue pane. Keep the pane open in Spotify to feed the four-track preview. Tracks played during this Ultratone session retain their artwork in **Recently played**. Missing upcoming thumbnails are matched automatically by verified title and artist from public cover-art catalogs and cached in **%LOCALAPPDATA%\Ultratone\Queue Art**, or supplied directly when using Spotify API / Spicetify integration. The desktop Queue pane provides titles and artists through Windows accessibility.


For direct Spotify queue access, a developer can set **ULTRATONE_SPOTIFY_CLIENT_ID** to an authorized Spotify app's public client ID when building or launching. In the Spotify developer dashboard, register **http://127.0.0.1:43837/ultratone** as a redirect URI. Selecting the Spotify source starts the browser authorization. Tokens stay in memory. Direct queue access is optional and subject to Spotify's account and app access rules.

## Optional Spotify integrations

**Spicetify** supplies the current track, playback clock, and upcoming entries and covers available in the Spotify client. It sends these to Ultratone over a local connection on this PC. With Spicetify installed, copy the bundled `ultratone-spicetify.js` into the **Extensions** folder of your Spicetify configuration directory. On Windows the default is **%APPDATA%\spicetify\Extensions**. Run the commands below, then select **Spotify** in Ultratone. **Receiving playback data from Spicetify** in Settings confirms the bridge is active. [Spicetify extension installation](https://spicetify.app/docs/customization/extensions)

```powershell
spicetify config extensions ultratone-spicetify.js
spicetify apply
```

**Spicy Lyrics** in this build uses the provider’s legacy client-key API. A new integration for native Ultratone requires an approved Server app and a backend that holds the secret key. Local files, LRCLIB, and Unison supply other word timing. [Spicy Lyrics key rules](https://developers.spicylyrics.org/docs/keys)

To report a problem, send the **template number**, the **audio source**, and the **song and playback time**. Include what you expected to happen and whether it also happens with **Sample**.

## Build

Use a 64-bit Windows Rust toolchain with the Windows SDK and Visual C++ linker (and [Inno Setup 6](https://jrsoftware.org/isinfo.php) to compile `installer.iss`). From this folder:

```powershell
cargo test --locked
cargo build --locked --release
.\package.ps1
```

Pass `-RequireInstaller` to `.\package.ps1` to fail if `ISCC.exe` is not installed. With the GNU Windows toolchain, use a MinGW-w64 linker. Portable LLVM-MinGW may require setting **RUSTFLAGS** to **-C link-self-contained=yes**.

Pushes to `main` build and test the Windows app in GitHub Actions and install Inno Setup 6 to build the installer. Each successful build publishes a new GitHub Release with `Ultratone-Setup-<version>.exe`. The release number uses the Cargo version and the workflow run number.
