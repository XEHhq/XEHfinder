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
| Space, t | Mark items, open their File Tools menu |
| c | Convert or compress the selected image or PDF page |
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

## Convert and compress

Select an image or PDF and press **c**. Fill in the conversion form with
**Tab** or the arrows, then press **Ctrl+S**. Leaving the output name empty
creates a sibling such as `photo.converted.webp`. Finder keeps the source and
refuses an existing output name.

- **Format** accepts PNG, JPEG, WebP, AVIF, HEIC, GIF, BMP, TIFF, ICO, PPM,
  and PDF where the installed ImageMagick build supports the chosen codec.
- **Size** accepts pixel dimensions such as `1280x720` or a ratio such as
  `16:9`. **Pad** adds white space, **crop** fills the canvas, **stretch**
  adjusts both axes, and **fit** preserves the source proportions within the
  chosen bounds.
- **Quality** accepts 1 to 100. Lower settings generally produce smaller
  lossy images. PNG stays lossless and uses the setting for compression effort.
- **Page** selects one PDF page to render, starting at 1. Image input uses
  the first frame and produces one image or a one-page PDF. Conversion removes
  image metadata.

Install ImageMagick for conversion and Poppler's `pdftoppm` for PDF input.
On Arch Linux, those commands are provided by `imagemagick` and `poppler`.

```sh
xehfinder --convert photo.png photo.pdf 1280x720 crop 80
xehfinder --convert document.pdf page.jpg 1600x900 pad 70 2
```

## File tools

Press **Space** to mark files or folders as one group, then press **t** or
right-click to open the File Tools menu inside the browser. Click an action or
choose it with the arrow keys and Enter. With no marks,
the menu uses the focused item. **Enter** runs the chosen action or opens
its options in the side panel. **Esc** clears marks from the browser.

Copy, cut, duplicate, and Trash work on selections regardless of filename
extension. Copy or cut from the menu or with **y** or **x**, then use **p** in the
destination. Archive a selection in one ZIP, TAR, TAR.GZ, TAR.BZ2, or TAR.XZ, or
compress each file separately using Gzip, Bzip2, or XZ.

Format-specific actions depend on the installed backends and selected files.
The menu lists actions shared by the whole selection first, then compatible
subsets labeled with their size (for example, **2 of 3 · Convert to WebP**).
An action with a count applies only to those files. Finder can convert mixed
images and PDFs to JPG, extract supported archives together, or transcode
videos to MP4, WebM, and MKV. With Pandoc installed, it can convert documents
such as Markdown, HTML, RST, DOCX, and ODT to Markdown, HTML, RST, plain text,
Org, or LaTeX. Successful exports go into a new numbered `Finder exports`
directory beside the source files.

| Action | Result |
| --- | --- |
| `merge` | Append PDFs after the selected PDF, in the order entered. Separate paths with `\|`. |
| `pages` | Extract or reorder pages into a new PDF. Use `3,1-2` or `5-2`. |
| `split` | Save each page as a separate PDF in a new folder. |
| `svg` | Export the first PDF page as SVG, preserving vector graphics and embedded raster images. |
| `text`, `info` | Export selectable PDF text or document information to a text file. |
| `zip`, `tar`, `tar-raw`, `tar-xz`, `tar-bz2` | Create a ZIP, TAR.GZ, TAR, TAR.XZ, or TAR.BZ2 archive. |
| `unpack`, `list` | Extract an archive into a new folder or save its file listing. |
| `gzip`, `bzip2`, `xz`, `decompress` | Compress or decompress a single file. |
| `mp3`, `wav`, `flac`, `opus`, `m4a` | Convert audio or extract the first audio track from a video. |
| `csv`, `tsv`, `json` | Convert a CSV, TSV or JSON table. JSON uses an array of records with scalar values. |

Audio tools use FFmpeg. For MP3, Opus, or M4A, the optional argument is
a bitrate in kbps from 32 to 320. WAV and FLAC are lossless.
PDF tools use Poppler and do not perform OCR on scanned pages. Archive and
table tools use Python 3. Archive extraction accepts regular files and
directories, and skips extraction if a member is unsafe or exceeds the
entry and size limits.

```sh
xehfinder --file-tool merge first.pdf combined.pdf 'second.pdf | third.pdf'
xehfinder --file-tool pages document.pdf selected.pdf '3,1-2'
xehfinder --file-tool zip Documents documents.zip
xehfinder --file-tool json table.csv table.json
xehfinder --file-tool mp3 clip.mp4 audio.mp3 128
```

## SSH file browsing

Install `sshfs` on your Linux desktop. The VPS needs OpenSSH's SFTP
subsystem. XEHfinder uses your existing OpenSSH configuration, agent, keys,
and known hosts. For a custom port, jump host, or identity, use a host alias
from `~/.ssh/config`.

Press **s** and enter an SSH host, optionally followed by a remote directory.
You can also connect directly from the terminal.

```sh
xehfinder --ssh user@vps
xehfinder --ssh my-vps '/var/www/My Site'
```

Press **a** or choose **+ Save SSH** in Places to save the host and directory.
While connected, the form starts with the current remote location. Click a
saved connection, or highlight it and press **Enter**, to connect again.
Press **Delete** on a saved connection to remove it from Places after confirmation.
Finder stores the host and directory in `~/.config/xehfinder/ssh-connections.toml`.
OpenSSH continues to handle credentials, and Finder shows an animated bar
while the connection is being established.

The SSH session starts at the server root by default. Within a mounted
directory, **g** treats paths starting with `/` as relative to the root of
that mount. Browse, open, edit, rename, or create files with the usual controls.
File tools run using locally installed tools and save their results on the VPS
when the current directory is remote. Select a local bookmark to switch between
local and remote directories, then use **y**, **x**, and **p** to copy or move
files. Press **s** again to go to the root of the SSH mount, **F5** to refresh,
or **S** to disconnect.

**Delete** on the VPS requires typing `yes` and removes the selected entries
permanently. Local files use the desktop Trash.

SSHFS keeps its symlink containment behavior. Use relative links whose
targets stay within the mounted directory.
