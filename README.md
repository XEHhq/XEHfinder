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
| Enter | Open a folder, bookmark or file |
| Backspace, Left | Go up a folder, go back |
| Tab | Switch between bookmarks and files |
| /, g | Filter the list, jump to a directory |
| n, Shift+N | Create a folder or an empty file |
| r | Rename |
| y, x, p | Copy, cut and paste |
| Delete | Confirm moving the selection to Trash |
| ., Shift+R | Toggle hidden files, reload settings |

Click a row to select it, or scroll with the mouse. Opening files uses `xdg-open`, Trash uses `gio trash`, and file transfers use GNU coreutils. A transfer checks for name collisions and uses no-overwrite options.

Run `xehfinder --print-config` to see the default settings. Save edits to `$XDG_CONFIG_HOME/xehfinder/config.toml` (normally `~/.config/xehfinder/config.toml`) and press Shift+R to reload. Reorder `panes`, change the sidebar widths, or remove either optional pane. Set `bookmarks` to absolute paths. Optional `accent`, `folder_color`, and `image_color` values accept quoted `#RRGGBB` colors.

Distributed under the [XEH Product License](LICENSE). The QuickShelf dependency retains its own license, included in binary packages.
