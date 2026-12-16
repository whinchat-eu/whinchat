# Themes

A theme is data: one JSON file with a version, a name and every colour role of
the interface. The built-in themes are such files (`crates/whinchat-gui/qml/themes/<id>.json`);
a theme made by a person will be one too. The file is checked by `Themes.validate`
(`qml/Themes.js`) before it is used. Loading a user theme from a disk is not
implemented yet; only the format and the validator exist.

## Built-in themes

| Name (setting, `--theme`) | Shown as | Notes |
|---|---|---|
| `system` | System | `light` or `dark`, as the desktop asks |
| `light`, `dark` | Light, Dark | the default look |
| `high-contrast-light`, `high-contrast-dark` | High contrast | level `aaa`: text 7:1, graphics and borders 4.5:1 |
| `solarized-light`, `solarized-dark` | Solarized | the Solarized palette, nudged where it fell below 4.5:1 |

The choice is saved as `theme` in `gui.json`. `--theme <name>` overrides it for one run.

## File format (version 1)

```json
{
  "version": 1,
  "id": "solarized-dark",
  "name": "Solarized dark",
  "dark": true,
  "contrast": "aa",
  "colors": { "canvas": "#002b36", "...": "..." },
  "avatarColors": ["#1b6e9e", "#2f6e4a"]
}
```

| Field | Type | Meaning |
|---|---|---|
| `version` | number | must be `1`; a later format gets a new number and old readers refuse it |
| `id` | string | 1 to 40 characters of `a-z`, `0-9`, `-`, starting with a letter; equals the file name |
| `name` | string | 1 to 60 characters, shown to people |
| `dark` | bool | the theme is dark (images and the brand mark pick their variant by it) |
| `contrast` | `"aa"` or `"aaa"` | optional, default `"aa"`: the level the validator holds the colours to |
| `colors` | object | every role below, nothing else |
| `avatarColors` | array | 1 to 16 fills for avatars; `avatarText` must reach the text level on each |

Unknown fields and unknown roles are errors, so a typo cannot pass silently.

### Colour values

`"#rrggbb"`, hex digits in either case. `scrim` may also be `"#aarrggbb"` (alpha first, Qt order).
A role may also say `"@accent"`, `"@accentText"`, `"@accentHover"`, `"@accentPress"` or `"@link"`:
it then takes the value of that role, after the person's accent colour (below) was applied.
A reference never points to another reference.

### Roles

| Group | Roles |
|---|---|
| Surfaces | `canvas` (window), `panel`, `card`, `line` (dividers), `outline` (borders of inputs and buttons), `hover`, `press`, `scrim` (behind dialogs) |
| Text | `text`, `muted`, `link`, `focus` (focus ring) |
| Accent | `accent` (button fill, selection), `accentHover`, `accentPress`, `accentText` (text on those three) |
| Bubbles | `bubbleOther`, `bubbleOtherText`, `bubbleOtherMuted`, `bubbleOwn`, `bubbleOwnText`, `bubbleOwnMuted` |
| Sidebar | `sidebar`, `sidebarHover`, `sidebarSelected`, `sidebarField`, `sidebarOutline`, `sidebarLine`, `sidebarText`, `sidebarMuted`, `sidebarFocus`, `rail` |
| Status | `success`, `danger`, `dangerBg`, `dangerFill`, `dangerOn` (text on `dangerFill`), `warn`, `warnBg` |
| Presence | `presenceAvailable`, `presenceBusy`, `presenceAway`, `presenceOther`, and the same with the suffix `Night` for the sidebar |
| Protection levels | `levelUnprotected`, `levelEncrypted`, `levelE2e`, `levelUnknown`, and the same with `Night` |
| Avatars | `avatarText` |

## What the validator requires

`Themes.validate(object)` returns `{ ok, errors }` and lists every problem, not just the first:

- the structure above: version, id, name, `dark`, all roles, valid colours, nothing unknown;
- the contrast of these pairs (WCAG 2.x ratio). Text pairs need 4.5:1 at `aa` and 7:1 at `aaa`,
  graphic pairs (borders, focus rings, dots and icons) need 3:1 and 4.5:1:
  - `text` on `canvas`, `panel`, `card`, `hover`, `press`; `muted`, `link`, `success`, `danger`, `warn` on `canvas`, `panel`, `card`
  - `outline` and `focus` on `canvas`, `panel`, `card` (graphic); `outline` on `bubbleOther` (graphic)
  - `accentText` on `accent`, `accentHover`, `accentPress`
  - bubble text and muted text on their bubble
  - `sidebarText` on `sidebar`, `sidebarHover`, `sidebarSelected`, `sidebarField`, `rail`; `sidebarMuted` on `sidebar`, `sidebarSelected`; `sidebarOutline` and `sidebarFocus` on `sidebar` (graphic)
  - `dangerOn` on `dangerFill`, `danger` on `dangerBg`, `warn` on `warnBg`
  - each presence and level colour on `card`, each `Night` variant on `sidebar` (graphic)
  - `avatarText` on every avatar colour

An incomplete theme, a malformed colour or any pair below its limit is rejected as a whole.

## Custom accent colour

The person may choose an accent colour (`accent` in `gui.json`, `--accent <#rrggbb>` for one run,
`App.setAccent`; empty means the theme's own). It replaces `accent`, `accentHover`, `accentPress`,
`accentText` and `link` of any theme and is used for buttons, links and selections.
`Themes.deriveAccent` keeps it readable at the theme's level (4.5:1, or 7:1 at `aaa`):

1. Button fill: the text on the fill and on its hover and press states (lightness +0.07 and -0.06)
   must reach the limit, with the theme's `accentText`, white or black. If no text colour does, the
   lightness moves to the nearest value that works; hue and saturation stay.
2. Link: the accent as text on `canvas`, `panel` and `card` must reach the limit. Otherwise its
   lightness moves to the nearest value that does.

The settings page shows what was changed ("Buttons use #... instead", "Links use #... instead")
or that the colour is fine, with the ratios. The saved value is the colour the person chose,
so another theme re-checks it against its own surfaces.

## Where it lives

- `qml/themes/*.json`: the built-in files, embedded by `src/core/themes.rs`; `App.themeJson(id)` hands the text to QML.
- `qml/Themes.js`: contrast maths, `validate`, `parse`, `deriveAccent`, `resolve` (pure functions).
- `qml/Theme.qml`: the singleton the components read; `Main.qml` binds `mode`, `accentChoice` and `themeText` to it.
- `qml/tests/tst_themes.qml`: tests of the maths, the validator, every built-in theme with extreme accents.
  Run `tools/run-gui-tests.sh`.

To add a built-in theme: add the file, list its id in `THEMES` (`src/core/settings.rs`), in `builtin`
(`src/core/themes.rs`), in `Theme.builtinIds` and `SettingsGeneral.themeIds`, add the `theme-<id>`
texts in every language and the id to the `theme-` family in `tools/check-gui-texts.sh`.
