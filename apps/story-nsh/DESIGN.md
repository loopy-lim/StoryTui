# StoryTUI (NSH) — Design

An interactive-fiction reader: a bookshelf, a reading column, and a composer.
The visual language is **paper and lamplight** — a rainy-cafe paperback, not a
dashboard: warm cream paper in the light theme, a deep umber night-café in
dark, one brass accent for every commit and emphasis, serif display type over
sans interface text.

## Foundations

| Token | Light (paper) | Dark (night café) |
|---|---|---|
| background | warm cream `oklch(0.968 0.007 85)` | deep umber `oklch(0.175 0.012 55)` |
| card | lighter cream | raised umber |
| primary | brass `oklch(0.51 0.105 62)` | candle amber `oklch(0.80 0.115 78)` |
| success / warning / destructive | moss / ochre / brick | lighter of each |

- **Radius**: 10pt controls (`theme.radius`), `rounded-lg` fields and menus,
  `rounded-xl` cards and rows, `rounded-full` pills and the composer field.
- **Type**: interface text in the system sans; display moments (page and
  dialog titles, book covers, choice numbers, empty-state glyph) in `serif`.
- **Spacing**: the 2/4/8/12/16/24/32 scale; groups 12, sections 24, page
  padding 16.

## Screens

### 서재 (library)

A bookshelf: each pack is a **book** — a 64×90 tinted cover panel with the
title's initial in serif brass, beside the title (serif, xl), meta line, and
a small brass "이야기 열기" affordance. Rows are hairline cards (`rounded-xl`)
that lift the border to brass on hover. The empty state is a serif ☂ with a
quiet hint.

### 이야기 (reading)

- **Folio line** first: `2턴 · 카페 나무` as a letter-spaced running head with
  a hairline to the edge, stat folios (`호감 1 · 신뢰 2 · 긴장 8`, tabular
  figures, labels muted) aligned right.
- **The narration** fills a **620pt measure**, centered: markdown via
  `text_view` (selectable, serif, 16pt/27pt), openings render their `#`
  headings, past turns rest at 72% opacity, new turns rise with FadeInUp.
- The **player's echo** is a margin note: brass hairline bar, italic, muted.
- **Choices** are a numbered list — serif brass numerals, label and preview
  stacked, the risk as a colored dot **plus** its Korean label at the row's
  end (never color alone).
- The **composer** is a pill field on card with the brass 보내기 commit;
  the busy state breathes a brass lamp above it.

### 설정 (settings)

Chapter labels over hairline cards; fields and select triggers share the
`rounded-lg` card inset look so text aligns across a row.

## Interaction states

| State | Treatment |
|---|---|
| hover (pointer) | border → brass, surface → amber tint at half strength |
| pressed | 0.8 opacity, 0.98 scale, 150ms |
| focus-visible | 2pt brass ring offset 2pt outside the control |
| disabled | 45% opacity, no shadow, no hover |
| busy | breathing brass dot + engine's loading label + 그만두기 |
| error | margin-note banner: brick left bar, 7% tint, dismissible |

Touch targets stay ≥ 44pt (min-h on every control and row); keyboard order
follows the reading order, Return submits the composer.

## The keyboard

The composer is the only text entry on the story page, and the keyboard is
treated as a guest overlay, never a mode:

- **It never covers anything**: the story page's root carries `pb_keyboard`
  (unless a hardware keyboard is set, below), so the composer rides directly
  above the IME and the reading column shrinks above it (the chat pattern).
  The reading scroll also carries `min_h(0)` — a flex item's default
  `min-height: auto` would let a long narration push the composer below the
  screen instead of scrolling.
- **Drag to dismiss**: the reading scroll has `keyboard_dismiss_mode(OnDrag)`
  and `keyboard_taps(Handled)` — scrolling the prose puts the keyboard away.
- **Sending dismisses**: `dismiss_keyboard()` on submit, so the new turn is
  read, not typed over.
- **Back is guarded**: the app root's `on_back_press` closes an open
  keyboard instead of navigating — one Back cannot eject the reader from
  the session while typing. A second Back navigates normally.
- **Hardware keyboards**: some tablets report the IME's inset on focus even
  though Android never raises the IME (a keyboard cover is attached); the
  inset is indistinguishable from a real software keyboard, so padding for
  it would push the composer below the screen. The settings page has a
  “하드웨어 키보드 사용” switch (persisted in settings.json): with it on, the
  story page drops `pb_keyboard` and the Back guard stands down — the
  reader types on the physical keyboard and the layout never pads.

## Motion

Entrances only where content arrives: staggered FadeInUp for shelf rows
(50ms steps, capped), FadeInUp per narration block, Breathe for the busy
lamp. Nothing else animates; feedback is instant opacity/scale.
