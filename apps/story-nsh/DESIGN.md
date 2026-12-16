# StoryTUI (NSH) — Design

An interactive-fiction reader: a bookshelf, a reading column, and a composer.
The visual language is **paper and lamplight** — a rainy-café paperback, not a
dashboard: warm cream paper in the light theme, a deep umber night-café in
dark, one brass accent for every commit and emphasis, serif display type over
sans interface text.

## Foundations

| Token | Light (paper) | Dark (night café) |
|---|---|---|
| `background` | warm cream `oklch(0.968 0.007 85)` | deep umber `oklch(0.175 0.012 55)` |
| `card` | lighter cream `oklch(0.988 0.004 85)` | raised umber `oklch(0.222 0.014 55)` |
| `popover` | bright paper `oklch(0.99 0.003 85)` | elevated umber `oklch(0.235 0.014 55)` |
| `primary` | brass `oklch(0.51 0.105 62)` | candle amber `oklch(0.80 0.115 78)` |
| `secondary` / `muted` | warm parchment | muted umber |
| `accent` | soft amber tint | warm umber tint |
| `success` / `warning` / `destructive` | moss / ochre / brick | lighter of each |

- **Radius**: `theme.radius` (`10pt`) for buttons and controls, `rounded-lg`
  (`8pt`) for fields, menus and inner rows (concentric inside `rounded-xl`
  cards), `rounded-xl` (`12pt`) for cards and pack rows, `rounded-full` for
  pills, switches, status dots and the composer field.
- **Type**: interface text in the platform sans (`text-xs` 12pt, `text-sm`
  14pt, `text-base` 16pt, `text-lg` 18pt, `text-xl` 20pt); display moments
  (page/modal titles, book covers, choice numerals, reading prose, empty-state
  glyph) in `serif`. Comparable numbers use `tabular-nums`.
- **Spacing**: the 2 / 4 / 8 / 12 / 16 / 24 / 32pt scale (`gap-0.5` …
  `gap-8`); parts of one control `gap-1`/`gap-2`, content groups `gap-3`,
  separate groups `gap-4`, sections `gap-6`, page padding `p-4`.
- **Alignment spines**:
  - Library (`서재`): centered `680pt` column, shared `16pt` horizontal inset.
  - Reading (`이야기`): centered `620pt` column for folio head, prose, choices,
    and composer bar alike so reading and composing share exact leading and
    trailing edges.
  - Settings (`설정`) & modals: centered `620pt` form column.
- **Platform targets**:
  - **Desktop (Linux, macOS, Windows) & Web**: custom app-themed title bar
    (`TitleBarStyle::Hidden`, `52pt` height, native window-control insets from
    `title_bar()`, drag background, interactive controls `window_drag(false)`),
    keyboard shortcuts (`mod+,` Settings, `Esc` dismiss), hover washes, and
    visible focus rings.
  - **Mobile (iOS, Android)**: native system header (`title` + `header_right`),
    `≥ 44pt` touch targets, `pb_keyboard` + `OnDrag` dismissal, Back guard.
  - **TUI**: keyboard-first navigation on whole cells, file picker hidden where
    unsupported.

## The `ui` Layer (`src/ui/`)

All pages compose controls from `src/ui/` rather than styling `nsh_base`
controls inline:

- `ui::motion` — duration tokens (`INSTANT` 120ms, `FAST` 180ms, `BASE` 240ms,
  `SLOW` 360ms, `SLOWER` 500ms), press scales (`0.97` buttons, `0.985` rows),
  and `reduce_motion()`-aware builders.
- `ui::button` — `primary_button`, `secondary_button`, `ghost_button`,
  `danger_ghost_button`, `icon_button`.
- `ui::input` — `text_input`, `textarea`, `composer_input`, `field`.
- `ui::controls` — `toggle_switch` (styled track + sliding thumb),
  `select_control` (shared popup surface + enter/exit motion),
  `segmented_tabs` (`tabs` with sliding indicator).
- `ui::menu` — `overflow_menu`, `menu_row`, `menu_danger_row`, `menu_divider`,
  `menu_section_label`.
- `ui::dialog` — `modal_page` (shared header with serif title + close action,
  centered `620pt` content column, safe area + keyboard inset).
- `ui::parts` — `page_header`, `card`, `section_title` (`role="header"`),
  `badge`, `risk_badge`, `empty_state`, `notice_banner`, `spinner_row`,
  `separator`.

## Screens

### 서재 (library)

A calm bookshelf (`max-w-680pt`): header with `"서재"` and `"설정…"`, section
header `"이야기"` with `"카드 가져오기…"` aligned on one row. Each pack is a
book card (`rounded-xl`) with a 64×90 tinted cover panel, serif title, concise
language label, and brass `"이야기 열기"` cue. Alternate greetings open in a
shared `modal_page` with scannable opening cards.

### 이야기 (reading)

- **Header**: reactive story title + `"⋯"` session menu (visible on both
  desktop custom title bar and mobile native bar).
- **Folio line**: single horizontal row (`flex_row`) with `2턴 · 카페 나무`
  running head on the left, hairline rule across the middle, and tabular stat
  folios (`호감 · 신뢰 · 긴장` + signed deltas) aligned right.
- **Narration**: `620pt` centered measure, selectable serif markdown (`16pt /
  27pt`), past turns at 72% opacity, new turns rising cleanly; supports `독서`,
  `채팅`, and `비주얼 노벨` modes from the same history.
- **Player echo**: brass margin-note bar (or right-aligned bubble in Chat).
- **Busy strip**: compact inline bar with breathing brass lamp, status text,
  `"다시 생성"` and `"그만두기"`.
- **Choices**: numbered card list (`serif` brass numerals, label + preview,
  trailing `risk_badge` dot + Korean label — never color alone).
- **Composer**: centered `620pt` pill input + brass `"보내기"` commit button.
- **Session menu (`⋯`)**: grouped by task (`진행`, `집필 도구`, `기록·미디어`,
  `저장`, `세션`) so common actions scan immediately.

### 설정 (settings)

Clean 3-section layout (`이야기 엔진`, `읽기와 문체`, `기기`) in a centered
`620pt` column:

- Field labels sit cleanly inside cards (no nested section hairlines).
- **읽기 방식**: 1-tap `segmented_tabs` (`독서 | 채팅 | 비주얼 노벨`) with a
  sliding selection indicator.
- **서버 모드**: `서버 주소`, `모델`, and `연결 확인·모델 목록` up front;
  discovered models appear as quick-pick buttons; the 4 per-role overrides
  (`감독`, `집필`, `선택지 재생성`, `번역`) stay tucked behind a collapsible
  `"역할별 모델 세부 설정"` toggle (auto-expanded when any override is set).
- **하드웨어 키보드 사용**: visible styled `toggle_switch` (track + animated
  thumb).

### 모달 (save/load, journal, editor, gallery, greetings)

All modals share `ui::modal_page`: top bar with serif title and close button,
hairline divider, scrollable centered `620pt` body, and consistent `ui` fields
and cards.

## Interaction states

| State | Treatment |
|---|---|
| hover (pointer) | border → `ring`, subtle `accent` wash (`INSTANT` 120ms) |
| pressed | `0.97` scale on buttons (`0.985` on cards/rows), deepened tone (`FAST` 180ms) |
| focus-visible | `2pt` `ring` outline offset `2pt` outside the control |
| selected / checked | persistent `card`/`primary` surface + contrast foreground (never a leading-edge bar) |
| disabled | `45%` opacity, no shadow, no hover/press |
| busy | breathing brass dot + engine loading label + inline cancel/retry |
| error | margin-note banner: brick left bar, 7% tint, dismissible |

## The keyboard

- **Never covers the composer**: story root carries `pb_keyboard` unless
  `hardware_keyboard` is on; reading scroll carries `min_h(0)`.
- **Drag to dismiss**: `KeyboardDismissMode::OnDrag` and `KeyboardTaps::Handled`.
- **Sending dismisses**: `dismiss_keyboard()` on submit.
- **Back guard**: `on_back_press` closes an open software keyboard before
  popping navigation.

## Motion inventory

Every state change across all screens, its native NSH tool, tokens, and reduced-motion behavior:

| Screen | State change | Tool & tokens | Reduced motion |
|---|---|---|---|
| All | Button hover wash | Style transition (`transition_colors`, `INSTANT` 120ms) | Instant color change |
| All | Button press feedback | Style transition (`transition_transform`, `FAST` 180ms, scale `0.97`) | Opacity/color feedback only, no scale |
| All | Pack card / choice row press | Style transition (`transition_transform`, `FAST` 180ms, scale `0.985`) | Opacity/background feedback only, no scale |
| All | Menu & Select popup open/close | `popup_starting_style` / `popup_ending_style` (`opacity 0`, `scale 0.97`, `translate_y -4pt`, `BASE` 240ms) | Instant appear/disappear |
| All | Navigation push / pop | Native `nav_stack` transition | System reduced-motion behavior |
| Library (`서재`) | Pack shelf rows arriving | `MotionPreset::FadeInUp` staggered `50ms` steps, capped at 8 rows | Instant appear (no enter motion) |
| Library (`서재`) | Loading / opening indicator | `MotionPreset::Breathe` on brass lamp dot | Static solid brass lamp dot |
| Story (`이야기`) | New narration turn arriving | `MotionPreset::FadeInUp` per committed block | Instant appear |
| Story (`이야기`) | Generation busy indicator | `MotionPreset::Breathe` on brass lamp dot | Static solid brass lamp dot |
| Settings (`설정`) | Reading mode segment change | `tabs` native sliding `indicator_style` (`BASE` 240ms) | Indicator snaps without slide |
| Settings (`설정`) | Hardware keyboard switch toggle | `switch` `track_style` `transition_colors` + `thumb_style` `transition_transform` (`FAST` 180ms, `translate_x 20pt`) | Instant state change |
| Settings (`설정`) | Role-model disclosure expand/collapse | Conditional `when` region with clean instant layout | Instant |
| Modals | Dialog / AlertDialog present & dismiss | Native `dialog` / `alert_dialog` presentation | System reduced-motion behavior |
