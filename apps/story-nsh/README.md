# StoryTUI (NSH app)

The same deterministic story engine as the terminal app, as a native app
for the desktops and the phone, built with [NSH (Native
Shell)](https://nsh.dev). `App.tsx` mounts the NSH native window. The library, story screens and panels are TSX components. `state.ts` defines their contract with the Rust session in `src/bridge.rs`. No browser or web view is involved.

- The two interactive hosts share `story-core`'s `reduce`/`EngineEffect` loop,
  the `story-runtime` stream pump, and snapshot validation. NSH queues save
  reads and writes in order, independently of the current page.
- Everything UI-specific lives here: the library page, the story session
  (reading scroll, choices, free-input composer, save/load, undo), and the
  settings page. Look decisions are written down in [DESIGN.md](DESIGN.md).

## Running

Use NSH 0.10.0 and Rust 1.97 or newer. See the [migration record](../../docs/NSH-MIGRATION.md) for platform verification status.

```sh
nsh upgrade stable
nsh check apps/story-nsh
cargo run -p story-nsh                 # forwards to nsh run, using App.tsx
nsh run apps/story-nsh                 # dev host with hot reload
nsh run apps/story-nsh --target tui    # NSH terminal host; no system file picker
nsh run apps/story-nsh --target ios    # simulator (needs macOS)
nsh run apps/story-nsh --target android
# ARM64 tablet: point ANDROID_NDK_HOME at the installed NDK. QuickJS needs libclang.
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="--target=aarch64-linux-android26 --sysroot=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/sysroot"
nsh package apps/story-nsh --target android --abi arm64-v8a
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
Under **설정 → OpenAI 호환 서버**, choose the main or auxiliary model before
pressing **연결 확인·모델 목록**. Search the returned IDs or enter one directly.
The main server writes prose; the auxiliary server plans, refreshes choices and
translates. A blank auxiliary address shares the main server and its key. A
separate address uses its own key. Role IDs override the respective model.
**모델 프리셋 관리** saves named combinations of servers, models, pipeline,
sampling, streaming display and image settings. Keys stay in memory and must be
reentered after restarting or changing an endpoint. Use HTTPS for remote keys.

Autosaves are scoped to the pack; the old global
`autosave.json` remains a read-only fallback for its matching pack.

## Cards and media

### Backup and transfer

Open **서재 → 백업 · 데이터 이전** on a graphical host. Save the whole library or select a single story. A full ZIP includes story packs, lorebooks, assets, saves and their backup generations, plus settings and model presets. A single-story ZIP omits settings. API key fields are never serialized. The ZIP is **not encrypted**: it contains private conversations, media and, for full exports, server addresses. Choose a new filename; an existing backup is never replaced.

Choose **백업 파일 선택…** to preview a restore. The app checks paths, file hashes, packs, saves and cataloged media before installing anything. Identical files are reused. A conflicting pack and its saves are skipped, as are incompatible save generations. Settings replacement is opt-in and starts offline. Use a fresh `STORYTUI_HOME` if you need both versions of a conflicting story. Backups support up to 32 GiB (archive and expanded data) and 100,000 files. Individual ZIP entries are limited to 256 MiB, catalog media to 32 MiB each. Hidden pack paths and unsupported file types can prevent export. The picker opens a path rather than loading the whole backup into RAM. Allow twice the expanded size for staging and installation, plus room for the archive itself. Mobile pickers may also create a local copy.

The same picker accepts unencrypted RisuAI local `.bin` backups, current `RISUSAVE` databases and database JSON. Prefer a local backup: a standalone database lacks external media and cold storage payloads. Individual characters, global lore, supported media and chat rooms are converted. Each imported room gets a named save; the active room also becomes the initial autosave. Use **이야기 메뉴 → 불러오기…** to switch rooms. Model IDs and sampling presets can be added without replacing existing names. Configure your own server and credentials afterward. Imported modules start disabled. Groups, trash, native RisuAI plugin execution, chat-local lore and memory are not migrated. Encrypted, remote-only and legacy MessagePack databases require a new local export from RisuAI.

`tests/fixtures/risu-split.risudat` is synthetic data written by RisuAI's `RisuSaveEncoder` (upstream revision `a82c63f72ace7c1c03f7d1a7601dbd2c27302a9f`, gzip and split chats enabled). Its test key is a dummy string used to check credential exclusion.

Use **카드 가져오기…** in the library for PNG, JSON or CHARX cards. An identical file is rejected rather than replacing a pack. Import reports live in the new pack's `import-report.md`. On the NSH 0.9.0 terminal host, use the existing import CLI instead: the host does not implement `PickFiles`.

**이미지 → 이미지 생성** works even when story generation is offline. Configure an
OpenAI-compatible base URL (with or without `/v1`) returning `data[0].b64_json`,
or an API-enabled Stable Diffusion WebUI root such as `http://127.0.0.1:7860`.
Use **이미지 서버 모델 목록** or enter an ID/checkpoint. WebUI also accepts a
negative prompt, steps, CFG and seed (`-1` for random). Type the scene or use
**최근 본문 가져오기** and edit it. Only pressing generate sends the prompt and
style to the image service. Each request may be billed. Cancelling stops the
client from waiting, not necessarily the server from processing the request.
Results are saved to the current pack. Choose **최근 턴에 삽화 넣기…** and a
paragraph to place one. Automatic illustration placement reuses existing assets;
it never requests paid generation.

**에셋 갤러리…** adds local assets and edits their descriptions and tags. Choose a paragraph in the latest turn to pin an image. Automatic matches use the accepted prose, not a model's proposed asset ID. The save records the hash and caption; keep `assets/objects/` with the pack when moving a save. Missing images fall back to their captions. Reader, chat and visual novel layouts share the same history.

**인물·기억·로어북…** shows cast stats, memories and lore switches. Changes apply to the session. Use **이 팩에 로어북 저장** to update an existing `lorebook.toml` for future sessions. On macOS, local reading uses `say`. In server mode, speech synthesis is a separate opt-in request that sends the latest narration to the displayed endpoint. Opening the journal alone does not send it.

## Play modes and modules

Open **진행·모듈** in a story. Free chat hides suggestions. Mixed mode keeps both suggestions and the composer. Interactive fiction hides the composer while choices are available, except while editing. The recommendation count, instructions, fixed actions and risk labels are per story. A model may return fewer actions than requested.

Under **모듈 관리**, install a `.risum` or JSON file, review its warnings, select a scope, enable it and apply. Modules run in list order. Installation, replacement and restoration do not grant code permission. Global modules can change every story's prompts and generated text. Review the source before enabling a module: prompts and variables may reach your configured model. Do not put secrets in modules, notes or variables; full backups include these settings.

The importer supports a subset of RisuAI lore, prompts, CBS expressions, regex replacements and conditional triggers. It does not run native plugin code, load arbitrary HTML, or emulate every V2 trigger. Display substitutions use temporary variables. Input changes commit with the generated turn. Continuing a turn processes only the new prose. The `item.` variable prefix adds inventory entries.

[Travel notebook](tests/fixtures/travel-module.json) is a working example. The optional `storytui` JSON object adds `choices`, `panel`, `version` and a `script` with `language` (`lua` or `js`) and `code`. For example, `vars.hp = Number(vars.hp || 10) - 1; return text;` changes the room's HP in a JS output hook. Hooks receive `text` and `vars`, must return nonempty text, and have no host file or network APIs. JS RegExp is disabled; use module regex rules. Script approval expires on restart. These are resource-limited in-process interpreters, not OS sandboxes.

Limits: 32 packages, 2 MiB each, 16 MiB total. A room holds up to 128 variables (4 KiB per value, 64 KiB total). Module export shares the package, not conversations or permission grants.

## Tests

```sh
cargo test -p story-nsh
scripts/test-nsh-tsx.sh
```

The shell test drives the actual `App.tsx` against an isolated offline library. The earlier Rust UI under `tests/reference/` is only compiled with `reference-ui` for the Rust regression suite. It is not registered as an NSH app root.

One end-to-end test drives the whole app headlessly: the library scan, a
free-action turn, a manual save, leave + autosave resume, a slot load, and
a settings change — all against the deterministic built-in provider.
Loopback tests cover retry, server diagnostics, back navigation, resizing during translation, translation fallback, saved image selection, and explicit speech requests. `tests/writing.rs` covers editing across a resize and replay. `tests/library.rs` covers the file picker, alternate greetings and the gallery. These checks do not verify hardware playback or live models.
