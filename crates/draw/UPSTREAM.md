# Where this editor comes from

Excalidraw RS (<https://github.com/Venom-a/excalidraw-rs>, MIT), version 1.8.0, commit
`e523854` (its licence is `LICENSE`, and those of what it takes from others are in `licenses/`).

It is copied, not a dependency: the original is a desktop app whose library needs windows, file dialogs, the
computer's clipboard and fonts, and network code, none of which builds for a web page.

## What was taken

`src/`: canvas, chart, chart_window, color, commands, convert, crop, editor, elbow, embed, export, fill, find,
flowchart, fonts, freehand, geom, hyperlink, icons, keys, lang, minimap, model, note, numbers, pick, pie,
raster, recognize, rough, shape, sheets, snapping, text, trail, typing, ui. `assets/fonts`, and of
`assets/locales` and `assets/ours` the five languages Fileflop has.

## What is different

- `app.rs`: written anew from the original's editing methods; what the page has to do goes out as `Out`.
- `lib.rs`, `tests.rs`, `fixtures/`: Fileflop's.
- `present.rs`: only which elements are on which frame. `side.rs`: only the panel for finding words.
- `ui.rs`: the menu bar is the page's (close, name, save); no tabs, title bar, file and help menus, export,
  preferences, library, AI or web embed tools; a short list of fonts.
- `commands.rs`, `keys.rs`: without what was taken out.
- `text.rs`, `fonts.rs`, `raster.rs`: no fonts of the computer; egui's own font and Noto Emoji stand in.
  (So letters of scripts neither has, as Arabic, Hebrew and Chinese, show as boxes. The words stay in the file.)
- `hyperlink.rs`: a link is shown, never opened.
- `limits.rs`: Fileflop's. How big a drawing may be before it isn't opened; `lib.rs` and `app.rs` check it.
- `rough.rs`: hatch lines are spaced wider where a fill would take thousands.
- `raster.rs`, `export.rs`: pictures and exports have a largest number of pixels; an SVG holds pictures as `data:`
  addresses only.
- `canvas.rs`: the view is fitted to the content on opening; typed text has a longest length.
- `editor.rs`: a copy for saving (`snapshot_for_save`) and marking it saved (`mark_saved_as`).
- `model.rs`, `Cargo.toml`: the browser's clock in the page.
- `model.rs`: a big file is saved without indenting.
- `rough.rs`: a largest number of pieces a hatched outline is cut into.
- `icons.rs`: without the app's icon.
- `ui.rs`: says why a drawing is view-only in a narrow window.
- `assets/ours`: only the texts that are used. `assets/fonts`: Lilita One is the original file, not the two parts.
- Left out: AI, MCP and agents, updates, public libraries, the person's library, slides and presenting, PDF
  and PowerPoint export, tabs, file windows and everything for one desktop system.

## Updating

Compare the commit above with a newer one of the original (`git diff e523854 <new> -- src assets licenses`),
bring the changes into the files above, run `cargo test -p fileflop-draw`, and write the new commit here.

In a browser the fonts aren't built into the program: `scripts/web.sh` and the Dockerfile put `assets/fonts/*.ttf`
beside the page, and they're fetched from there when the first drawing is opened (`give_font`). A new font file
goes into `text::FILES`. SVG text support of resvg is off: there are no fonts of the computer to draw it with.
