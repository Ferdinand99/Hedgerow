# Design system

This page describes the visual rules of the launcher: the tokens (colours, spacing, radii and
motion), the small components that the pages are made of, and the rules for using them. The tokens are
the source of truth. When this page and the tokens file disagree, the tokens file is right.

## Where the tokens come from

The tokens are taken from the token block of the other Hedgerow apps (Vigilant Vole, and Nimble
Newt, which shares it). Those apps are licensed under the AGPL-3.0. They were written by the same
author, who holds the rights to them. The launcher uses only what it draws, and it has its own brand
colour, hedge green. The other apps keep the colour of their own.

Two files hold the tokens, and a test keeps them equal (the paper of the news banner is only in the
Rust file, see [below](#the-illustration-paper)):

| File | Role |
|---|---|
| `assets/design/_tokens.css` | The source. CSS custom properties, with `light-dark()` for the colours: the first value is the light theme and the second is the dark theme. |
| `crates/ui-model/src/theme.rs` | The same values as Rust constants (`LIGHT`, `DARK`, `METRICS`, and `PAPER` for the news banner), used by the window. |

`crates/ui-model/tests/theme.rs` reads the CSS and compares every colour and size with the Rust
constants (`palette_matches_tokens_css` and `metrics_match_tokens_css`). A change in one file without
the other fails CI. The same test file checks the contrast of the main pairs of text colours (see
[contrast](#colour)).

To change a token, change both files in the same pull request. To add one, add it to both and to
the `Palette` or `Metrics` type, and add it to the table below.

## Tokens

The values are in `assets/design/_tokens.css`. They are not repeated here, so this page can not be
out of date. The names and what they are for:

### Colour

| Token | Use |
|---|---|
| `--bg` | The window background. |
| `--surface`, `--surface-raised` | Panels, and panels that sit above the surface (a menu, a sheet). |
| `--sidebar`, `--card` | The side menu and the cards. They sit one step off the window background. |
| `--line` | Borders and dividers. A little transparent, so it works on any surface. |
| `--text`, `--text-2`, `--text-muted` | Main text, secondary text, and small labels that are not the main text. |
| `--brand`, `--on-brand` | The brand colour and the colour of text and icons on it. For the main button, focus and selection. |
| `--brand-soft` | The brand colour at low strength: the selected entry of the side menu, a focus ring. |
| `--link`, `--link-hover` | Links. They are darker (light theme) or lighter (dark theme) than the brand colour, so that they read as text. |
| `--ok`, `--warn`, `--bad`, `--info` | Status colours. |

The brand colour of the launcher is **hedge green**. In the dark theme the brand is `#8CC084`, the
text on it is `#0B0B0D` and links are `#A9D3A2`. The light theme has a darker green for the brand
and for links, so that text on white keeps its contrast. See the tokens file for the exact values.

Rules:

- **Status colours are for meaning only.** Green means done or fine, yellow means be careful, red
  means failed or risky, and blue means information. Do not use them to decorate. A catalog that is
  expired or has a wrong clock uses the warning colour, and a plain note uses the information
  colour.
- **Use the brand colour sparingly.** One main button on a page, and links, focus and selection.
- **Never rely on colour alone.** A status has an icon or a word as well.
- **Contrast.** Text on its surface has at least 4.5:1 (WCAG AA), also secondary and muted text,
  links, and the text on the brand colour. The tests in `crates/ui-model/tests/theme.rs` check the
  main pairs for both themes (text on the window and the surfaces, secondary text on the window,
  links on the window and the cards, muted text on the side menu, the text on the brand colour and
  the paper) and fail when a colour change breaks one of them. Check a new pair by hand or add it to
  the tests.
- **Both themes are first-class.** The window follows the light or dark setting of the system.
  Every screen is looked at in both. A colour that is not a token is defined once, with a value for
  each theme. Today these are the colour of a risky action (`danger_color` in
  `crates/launcher/src/ui/components.rs`) and the track of a progress line, the tinted band of an
  app page, the outline of a button and the scrim behind a sheet (`crates/launcher/src/theme.rs`).

### The illustration "paper"

News slides show line drawings with dark green strokes. These only read on a light ground, so the
banner has a **paper** that is the same in both themes: a light green-grey ground (`#E4EBDE`), with
its own border, title, accent and body colours (`PAPER` in `crates/ui-model/src/theme.rs`; it is in
the Rust file only, not in the CSS, so the equality test does not cover it, and the contrast tests
do). In the dark theme the paper
is a light card on a dark window, on purpose. Do not tint it with the theme, and do not put a drawing
on any other ground. A drawing comes in two files (`light` and `dark`, named after the theme). The
`light` one has dark strokes, and it is the only one that the launcher fetches and draws, on the
paper, in both themes. A drawing is a PNG (see the rule about pictures below).

### Spacing, radii and motion

| Token | Value |
|---|---|
| `--sp-1` to `--sp-6` | 4, 8, 12, 16, 20 and 24 px (0.25 to 1.5 rem) |
| `--r-sm`, `--r-md`, `--r-lg` | 10, 14 and 18 px |
| `--dur-press` | 120 ms, the feedback of a press |
| `--dur-ui` | 200 ms, changes in the page |
| `--dur-sheet` | 340 ms, a sheet that opens or closes |

These are the rules for new work. The window does not use `METRICS` yet: the radii and gaps in the
code are written as numbers, and there is no animation of a press, of a page change or of a sheet
yet. When one is added, use the steps of the
scale for gaps and padding, and the durations above. A radius belongs to the size of the thing:
small parts use the small radius, cards the medium and sheets the large.

### Type and icons

- **Font.** Inter (SIL Open Font License 1.1), built into the program in four weights (regular,
  medium, semibold and bold). The text of the window uses this family everywhere, so it looks the
  same on every system. The licence text is in `assets/fonts/Inter-LICENSE.txt` and in the notices.
- **Icons.** Single SVG files in `assets/icons/`, drawn on a 24 px grid with a stroke of 1.5 to
  1.75 px (a few are filled or heavier), in the same drawing set as the other Hedgerow apps. They have no colour of their own: they take the colour
  of the text they stand next to. An icon never stands alone without a label or an accessible name.
- **App icons.** The icon of an app comes from the catalog and is drawn from the local picture
  cache. While it is on its way, a tile with the first letter of the name stands in.

## Components

The pages are made of a few small components, written in the repository (the launcher does not use a
component library). They are in `crates/launcher/src/ui/components.rs` and the files next to it.

- **Button.** Three kinds. *Primary* has the brand colour and is the one main thing to do on a
  page or in a sheet. *Plain* is an outline. *Danger* is an outline in the colour of a risky action
  (uninstall). A button that can not be used gets no click handler and is drawn dim, not hidden, so
  the layout does not jump.
- **Icon button.** A square button with an icon (the "more" menu of a card, the cross of the
  download bar). It always has an accessible name.
- **Progress line.** Fills while a file is downloaded. When the total is not known it slides back
  and forth, and with reduced motion it stands still, about a third full.
- **Banner.** A strip at the top of the window about the catalog (expired, wrong clock, offline). It
  has an icon, one sentence and, when it helps, a retry button.
- **Card and list row.** An app, with its icon, name, a short line and the one action that fits its
  state (install, update, open). The same data is shown as a grid or as a list.
- **Sheet.** A question or a notice that must be answered before anything else (close the app that
  runs, confirm an uninstall). It covers the window with a scrim and has one main button.
- **Update box.** A quiet box in the side menu, above the status of the catalog, when a newer
  Hedgerow is on offer or something about the update needs to be said (the answer to "Check for
  updates", the progress, a failure). It has a short text, at most one button (a failure also has a
  small button to close it) and a link to the release notes (a sheet with plain text). Failures of the update are shown here and never as a
  toast, which is for apps. The same line is on the settings page.
- **Toast.** A short message after something failed, at the bottom right, with a close button.
- **Dot.** A round dot in a status colour next to a label.
- **News slide.** Eyebrow, title, text and, when there is somewhere to go, a link, on the paper with
  the drawing. Slides are shown newest first. On the page of an app, "what's new" shows the text of
  the newest news item of that app with **the date of the item itself**. The item does not say which
  version it is about, so no version is put next to the date.

## Rules for using them

- **Say it plainly.** Texts are short sentences in plain words, in both languages (`nb` and `en`).
  The two files in `crates/ui-model/locales/` have the same keys. A text that is added in one is
  added in the other.
- **One main thing.** At most one primary button in view in any place. The other actions are plain
  or are in a menu.
- **Keyboard first-class.** A button can be reached with Tab and used with Enter or Space, and a
  button that can be used shows a visible focus ring, a border in the brand colour. Do not remove
  it. New controls follow the same rule. Do not bind keys with the `secondary-` modifier: choose `cmd` or `ctrl`
  for the system you mean.
- **Accessible names.** Controls have a role and a name (`Role::Button`, an aria label). A banner is
  an alert. Anything that is only a picture has a name that says what it is.
- **Reduced motion.** The launcher asks the system whether the user wants less movement (Windows:
  animation effects off, macOS: "Reduce motion") and tells gpui. With it on, nothing moves on its
  own: the progress line without a known end stands still, and the news banner does not turn to the
  next slide by itself. Set `HEDGEROW_REDUCE_MOTION=1` to try it.
- **Motion has a reason.** For new motion, use the three durations of the tokens: a press answers in
  120 ms, a change in the page takes 200 ms, and a sheet 340 ms. Motion shows where something came
  from or went to. It does not decorate.
- **Nothing blocks the window.** The window never waits for the network, the registry or an
  installer. It shows what it knows and a progress line, and the backend sends events when the state
  changes.
- **Pictures come from the cache, and they are PNG.** The window has no network client. An image is
  drawn from a file that the backend has already checked (see
  [the security model](security.md#the-network)). Icons, screenshots and drawings that come from the
  catalog must be PNG files of at most 4096 x 4096 pixels and 5 MiB. An SVG from the network is
  refused. Only the icons that are built into the program are SVG. A picture that is not there yet,
  or is refused, is a tile or an empty box of the right size, so the layout does not jump when it
  arrives.
- **Say why something is not possible.** An action that is not available is not just missing. A
  card says that the app is updated by the app itself, that the catalog has expired, or that the
  launcher needs to be updated.
