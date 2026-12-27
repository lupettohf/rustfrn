# Design

Tokens are the custom properties at the top of `crates/frn-web/assets/style.css`.

- **Colour means a signal.** Green: receiving. Red: transmitting. Amber: needs attention.
  Everything else is a quiet grey-green, light and dark after `prefers-color-scheme`.
- **The on-air strip** is the one loud element: who speaks, since when, how much of the allowed
  time is used.
- **System fonts**, one family; size and weight make the hierarchy. No text below 12 px.
- **Layout:** sidebar and content up to 112 rem; below 48 rem the sidebar becomes a menu. Tables
  drop columns by the width of their container, and show the content under the name instead.
- **Contrast** at least 4.5:1 for text, 3:1 for borders of controls. Targets at least 24 px,
  44 px on phones.
- **Languages:** English texts in the code go through `tr()`; `it.json`, `de.json` and `fr.json`
  translate them. `cargo test` fails if one is missing. Names and messages of users are never
  translated.
- **No build step, no outside resources, no inline script or style** (content security policy).
