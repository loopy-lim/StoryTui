# StoryTUI (NSH app)

The same deterministic story engine as the terminal app, as a native app
for the desktops and the phone, built with [NSH (Native
Shell)](https://nsh.dev): one Rust codebase, platform UI on iOS and
Android, GTK on Linux, AppKit on macOS, Win32 on Windows.

- The two interactive hosts share `story-core`'s `reduce`/`EngineEffect` loop,
  the `story-runtime` stream pump, and snapshot validation. NSH queues save
  reads and writes in order, independently of the current page.
- Everything UI-specific lives here: the library page, the story session
  (reading scroll, choices, free-input composer, save/load, undo), and the
  settings page. Look decisions are written down in [DESIGN.md](DESIGN.md).

## Running

Use NSH 0.9.0 and Rust 1.97 or newer. See the [migration record](../../docs/NSH-MIGRATION.md) for platform verification status.

```sh
cargo run -p story-nsh                 # desktop (GTK on Linux)
export PATH="$HOME/.nsh:$PATH"
nsh run apps/story-nsh                 # dev host with hot reload
nsh run apps/story-nsh --target tui    # NSH terminal host; no system file picker
nsh run apps/story-nsh --target ios    # simulator (needs macOS)
nsh run apps/story-nsh --target android
nsh package apps/story-nsh --target android   # installable APK
```

Data lives under the platform's app-data directory (`STORYTUI_HOME`
overrides it; a `stories/` folder next to the executable is detected for
development). On first run the bundled `rainy-reunion` starter pack is
extracted into `stories/`. By default the offline built-in engine plays the
story; Settings switches to a local OpenAI-compatible server (e.g. MLX).
Under “집필 과정”, choose single-pass Korean or Director/Writer. Server mode also offers English drafting followed by Korean translation. Both hosts share `story-runtime` stream handling. Only committed prose enters saves.

Settings also has a “하드웨어 키보드 사용” switch for tablets with a keyboard
cover: Android never raises the IME there but still reports its inset on
focus, which would otherwise push the composer below the screen.

The story menu offers continuation, cast dialogue, editable action suggestions,
history edits, rewind and restart. Prefix a message with `@이름:` to direct it
to a cast member. Cycling versions is available after replaying a rewound turn.
Server model overrides apply to Director, Writer, choice refresh and translation
on the configured endpoint. Autosaves are scoped to the pack; the old global
`autosave.json` remains a read-only fallback for its matching pack.

## Cards and media

Use **카드 가져오기…** in the library for PNG, JSON or CHARX cards. An identical file is rejected rather than replacing a pack. Import reports live in the new pack's `import-report.md`. On the NSH 0.9.0 terminal host, use the existing import CLI instead: the host does not implement `PickFiles`.

**에셋 갤러리…** adds local assets and edits their descriptions and tags. Choose a paragraph in the latest turn to pin an image. Automatic matches use the accepted prose, not a model's proposed asset ID. The save records the hash and caption; keep `assets/objects/` with the pack when moving a save. Missing images fall back to their captions. Reader, chat and visual novel layouts share the same history.

**인물·기억·로어북…** shows cast stats, memories and lore switches. Changes apply to the session. Use **이 팩에 로어북 저장** to update an existing `lorebook.toml` for future sessions. On macOS, local reading uses `say`. In server mode, speech synthesis is a separate opt-in request that sends the latest narration to the displayed endpoint. Opening the journal alone does not send it.

## Tests

```sh
cargo test -p story-nsh
```

One end-to-end test drives the whole app headlessly: the library scan, a
free-action turn, a manual save, leave + autosave resume, a slot load, and
a settings change — all against the deterministic built-in provider.
Loopback tests cover retry, server diagnostics, back navigation, resizing during translation, translation fallback, saved image selection, and explicit speech requests. `tests/writing.rs` covers editing across a resize and replay. `tests/library.rs` covers the file picker, alternate greetings and the gallery. These checks do not verify hardware playback or live models.
