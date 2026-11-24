# StoryTUI (NSH app)

The same deterministic story engine as the terminal app, as a native app
for the desktops and the phone, built with [NSH (Native
Shell)](https://nsh.dev): one Rust codebase, platform UI on iOS and
Android, GTK on Linux, AppKit on macOS, Win32 on Windows.

- The headless crates (`story-core`, `story-model`, `story-provider`,
  `story-persistence`) are reused untouched — this app is another host
  around the same `reduce`/`EngineEffect` loop, like `apps/storytui`.
- Everything UI-specific lives here: the library page, the story session
  (reading scroll, choices, free-input composer, save/load, undo), and the
  settings page. Look decisions are written down in [DESIGN.md](DESIGN.md).

## Running

```sh
cargo run -p story-nsh                 # desktop (GTK on Linux)
export PATH="$HOME/.nsh:$PATH"
nsh run apps/story-nsh                 # dev host with hot reload
nsh run apps/story-nsh --target ios    # simulator (needs macOS)
nsh run apps/story-nsh --target android
nsh package apps/story-nsh --target android   # installable APK
```

Data lives under the platform's app-data directory (`STORYTUI_HOME`
overrides it; a `stories/` folder next to the executable is detected for
development). On first run the bundled `rainy-reunion` starter pack is
extracted into `stories/`. By default the offline built-in engine plays the
story; Settings switches to a local OpenAI-compatible server (e.g. MLX).
Settings also has a “하드웨어 키보드 사용” switch for tablets with a keyboard
cover: Android never raises the IME there but still reports its inset on
focus, which would otherwise push the composer below the screen.

## Tests

```sh
cargo test -p story-nsh
```

One end-to-end test drives the whole app headlessly: the library scan, a
free-action turn, a manual save, leave + autosave resume, a slot load, and
a settings change — all against the deterministic built-in provider.
