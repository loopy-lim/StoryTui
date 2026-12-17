# StoryTUI native reading surfaces

`App.tsx` keeps a single native window and Rust `Backend`. Switching reading modes must not start a new engine session, send a turn, or discard a draft. `Story.tsx` keeps a visible item and offset in the virtualized history rather than a pixel coordinate shared between layouts. `Panels.tsx` opens over the same session.

- **서재**: lead with book covers, names and rooms. Keep filters and sorting separate from the story's reading mode.
- **채팅**: put portraits in the collapsible conversation list. Identify the speaker once per response. Right-align the player's words and distinguish narration from direct speech. Expand suggestions in place.
- **소설**: pair a location plate with a paper-toned reading column. Small windows stack them. Open actions from the footer, not between paragraphs. Bookmarks refer to history block IDs in on-device NSH storage, scoped by room. They are not part of the save archive.
- **시네마**: layer the portrait over the location. Use a dark gradient behind the active paragraph. Put choices and free input to the right in landscape, below on narrower screens. Separate choices with hairlines and set the action, hint and risk on separate lines.
- **설정**: use a section list and an inline label/value editor. The section list moves above the editor on small screens. Model and generation settings stay separate from reading preferences.

Appearance follows room, then character, then the library default. Gameplay is independent: free chat, mixed input, or suggestions. A change of palette must not change how the next turn is generated.

`fonts/NotoSerifKR.woff2` is a Hangul, punctuation and Latin subset of Noto Serif CJK KR Regular (© 2017–2024 Adobe), distributed under the [SIL Open Font License](fonts/OFL.txt). The bundled face keeps Korean prose in a serif family even on devices whose system serif lacks Hangul.

Verify changes with `scripts/test-nsh-tsx.sh` and inspect the native host with `nsh run apps/story-nsh`. A reference test or web mock-up does not validate native text wrapping, keyboard behavior, artwork or scrolling.
