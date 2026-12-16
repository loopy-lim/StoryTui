# StoryTUI native reading surfaces

`App.tsx` owns a single native window and a persistent Rust `Backend`. Switching reading modes must not start a new engine session, send a turn, or discard a draft. `Story.tsx` owns reading position and following the latest turn. `Panels.tsx` opens over the same session.

- **채팅**: conversation navigation beside a compact message stream. Put the player's words on the right; keep the speaker's portrait and name next to the response. Collapse navigation when it would crowd the text.
- **소설**: use a paper-toned reading column, chapter number, location illustration and Korean prose. Keep choices after the text rather than inserting controls between paragraphs.
- **시네마**: use the location as a backdrop and the character as a separate foreground layer. Show a paragraph at a time with a dark gradient behind the text. Keep earlier dialogue accessible without leaving the scene.

Appearance follows room, then character, then the library default. Gameplay is a separate choice: free chat, mixed input, or suggestions. Never make a change of palette alter how the next turn is generated.

Verify changes with `scripts/test-nsh-tsx.sh` and inspect the native host with `nsh run apps/story-nsh`. A reference test or web mock-up does not validate native text wrapping, keyboard behavior, artwork or scrolling.
