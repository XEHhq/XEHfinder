# XEHfinder

A terminal file manager built on [QuickShelf](https://github.com/XEHhq/quickShelf) by Dev Borah (bitzzdev). QuickShelf handles terminal rendering and input. Finder runs independently of DEVdots and reads its Matugen-generated Kitty colors when present.

```sh
cargo build --locked --release
target/release/xehfinder ~/Documents
```

The three panes show bookmarks, folders and files, and metadata for the selected entry. The list distinguishes directories, images, and other files by label and color. Narrow terminals keep the file list visible.

| Keys | Action |
| --- | --- |
| Arrows, Page Up and Page Down | Select |
| Enter | Browse a folder or open a file in Finder |
| F11 | Expand the file pane or restore the sidebars |
| Esc, q | Back or cancel, quit from the browser |
| Backspace, Left | Go up a folder, go back |
| Tab | Switch between bookmarks and files |
| /, g | Filter the list, jump to a directory |
| n, Shift+N | Create a folder or an empty file |
| r | Rename |
| y, x, p | Copy, cut and paste |
| Delete | Confirm moving the selection to Trash |
| ., Shift+R | Toggle hidden files, reload settings |

Click a row to select it, or scroll with the mouse. Opening externally uses `xdg-open`, Trash uses `gio trash`, and file transfers use GNU coreutils. A transfer checks for name collisions and uses no-overwrite options.

Run `xehfinder --print-config` to see the default settings. Save edits to `$XDG_CONFIG_HOME/xehfinder/config.toml` (normally `~/.config/xehfinder/config.toml`) and press Shift+R to reload. Reorder `panes`, change the sidebar widths, or remove either optional pane. Set `bookmarks` to absolute paths. Optional `accent`, `folder_color`, and `image_color` values accept quoted `#RRGGBB` colors.

Distributed under the [XEH Product License](LICENSE). The QuickShelf dependency retains its own license, included in binary packages.

## Open and edit files

Enter opens UTF-8 text, including source files and formats such as JSON, TOML,
YAML, CSV, and logs. **Ctrl+S** saves the document. Markdown opens in a preview
with formatted headings and fenced code. **Ctrl+P** toggles between preview
and source. Escape returns to the browser. If edits are pending, Escape asks for
confirmation before discarding them.

PNG, JPEG, GIF, WebP, and BMP open in a color preview that fills the available
terminal area. Animated images show the first frame. Press **r** to rotate or
**h/v** to flip. **Ctrl+S** saves an edited PNG next to the original without
overwriting either file. **Ctrl+O** opens any selected document in its default
desktop application, including files Finder cannot preview. Text editing is
limited to UTF-8 files up to 2 MiB.

Run `xehfinder --install-desktop` to add Finder to the application menu. The
desktop launcher opens a regular Kitty window when available. Finder fills the terminal grid.
