use crate::files;
use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader};
use quickshelf::{
    event::{KeyCodeEvent, KeyEventCode as Key, MouseCodeEvent},
    state::AppState,
    Event,
};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use unicode_width::UnicodeWidthStr;

const TEXT_LIMIT: u64 = 2 * 1024 * 1024;

pub struct Editor {
    original: String,
    value: String,
    cursor: usize,
    markdown: bool,
    preview: bool,
    scroll: u16,
}

pub enum Content {
    Text(Editor),
    Image { pixels: DynamicImage, changed: bool },
    Unsupported,
}

struct ImagePreview {
    area: Rect,
    bounds: Rect,
    lines: Vec<Line<'static>>,
}

pub struct Document {
    pub location: Option<String>,
    path: PathBuf,
    content: Content,
    discard: bool,
    image_preview: Mutex<Option<ImagePreview>>,
}

impl Document {
    pub fn open(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        if !path.is_file() {
            return Ok(Self {
                location: None,
                path,
                content: Content::Unsupported,
                discard: false,
                image_preview: Mutex::new(None),
            });
        }
        let mut reader = ImageReader::open(&path)?.with_guessed_format()?;
        let content = if matches!(
            reader.format(),
            Some(
                ImageFormat::Png
                    | ImageFormat::Jpeg
                    | ImageFormat::Gif
                    | ImageFormat::WebP
                    | ImageFormat::Bmp
            )
        ) {
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(160 * 1024 * 1024);
            reader.limits(limits);
            Content::Image {
                pixels: reader.decode().map_err(io::Error::other)?,
                changed: false,
            }
        } else {
            let mut bytes = Vec::new();
            fs::File::open(&path)?
                .take(TEXT_LIMIT + 1)
                .read_to_end(&mut bytes)?;
            match String::from_utf8(bytes) {
                Ok(value)
                    if value.len() as u64 <= TEXT_LIMIT
                        && !value
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')) =>
                {
                    let markdown = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|ext| {
                            ["md", "markdown"]
                                .iter()
                                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
                        });
                    Content::Text(Editor {
                        original: value.clone(),
                        value,
                        cursor: 0,
                        markdown,
                        preview: markdown,
                        scroll: 0,
                    })
                }
                _ => Content::Unsupported,
            }
        };
        Ok(Self {
            location: None,
            path,
            content,
            discard: false,
            image_preview: Mutex::new(None),
        })
    }

    fn dirty(&self) -> bool {
        match &self.content {
            Content::Text(editor) => editor.value != editor.original,
            Content::Image { changed, .. } => *changed,
            Content::Unsupported => false,
        }
    }

    fn save(&mut self) -> io::Result<String> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Missing parent directory"))?;
        match &mut self.content {
            Content::Text(editor) if !editor.preview => {
                if fs::read_to_string(&self.path)? != editor.original {
                    return Err(io::Error::other(
                        "File changed on disk. Reopen it before saving.",
                    ));
                }
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                file.as_file()
                    .set_permissions(fs::metadata(&self.path)?.permissions())?;
                file.write_all(editor.value.as_bytes())?;
                file.as_file().sync_all()?;
                file.persist(&self.path)?;
                editor.original.clone_from(&editor.value);
                Ok("Saved".into())
            }
            Content::Image {
                pixels,
                changed: true,
            } => {
                let target = self.path.with_file_name(format!(
                    "{}.edited.png",
                    self.path.file_name().unwrap_or_default().to_string_lossy()
                ));
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                pixels
                    .write_to(file.as_file_mut(), ImageFormat::Png)
                    .map_err(io::Error::other)?;
                file.as_file().sync_all()?;
                file.persist_noclobber(&target)?;
                if let Content::Image { changed, .. } = &mut self.content {
                    *changed = false;
                }
                Ok(format!(
                    "Saved {}",
                    files::display(&target.to_string_lossy())
                ))
            }
            _ => Ok("No edits to save".into()),
        }
    }

    pub fn event(&mut self, event: &Event, state: &mut AppState) -> bool {
        if let Event::Key(key) = event {
            if key.code == Key::Esc {
                if self.dirty() && !self.discard {
                    self.discard = true;
                    state.set_message("Unsaved changes. Esc again discards them. Ctrl+S saves.");
                    return false;
                }
                return true;
            }
            if key.modifiers.ctrl && key.code == Key::Char('s') {
                state.set_message(self.save().unwrap_or_else(|error| error.to_string()));
                self.discard = false;
                return false;
            }
            if key.modifiers.ctrl && key.code == Key::Char('o') {
                let result = std::process::Command::new("xdg-open")
                    .arg(&self.path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Err(error) = result {
                    state.set_message(error.to_string());
                }
                return false;
            }
        }
        self.discard = false;
        match &mut self.content {
            Content::Text(editor) => editor.event(event, state),
            Content::Image { pixels, changed } => {
                if let Event::Key(key) = event {
                    let next = match key.code {
                        Key::Char('r') => pixels.rotate90(),
                        Key::Char('h') => pixels.fliph(),
                        Key::Char('v') => pixels.flipv(),
                        _ => return false,
                    };
                    *pixels = next;
                    *self
                        .image_preview
                        .get_mut()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                    *changed = true;
                }
            }
            Content::Unsupported => {}
        }
        false
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, state: &AppState, style: Style) {
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);
        frame.render_widget(
            Paragraph::new(format!(
                " {}{} ",
                self.location
                    .clone()
                    .unwrap_or_else(|| files::display(&self.path.to_string_lossy())),
                if self.dirty() { " *" } else { "" }
            ))
            .style(style.add_modifier(Modifier::BOLD)),
            rows[0],
        );
        let help = match &self.content {
            Content::Text(editor) => {
                editor.render(frame, rows[1], style);
                if editor.markdown {
                    "Ctrl+P Preview/edit · Ctrl+S Save · Ctrl+O Open externally · Esc Back"
                } else {
                    "Ctrl+S Save · Ctrl+O Open externally · Esc Back"
                }
            }
            Content::Image { pixels, .. } => {
                let mut cache = self
                    .image_preview
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if cache.as_ref().is_none_or(|preview| preview.area != rows[1]) {
                    *cache = image_preview(rows[1], pixels);
                }
                if let Some(preview) = cache.as_ref() {
                    frame.render_widget(Paragraph::new(preview.lines.clone()), preview.bounds);
                }
                "r Rotate · h/v Flip · Ctrl+S Save PNG copy · Ctrl+O Open externally · Esc Back"
            }
            Content::Unsupported => {
                frame.render_widget(
                    Paragraph::new("Preview unavailable for this file.").style(style),
                    rows[1],
                );
                "Ctrl+O Open with default application · Esc Back"
            }
        };
        state.render_notice(frame, rows[2], help);
    }
}

fn dimensions(value: &str, cursor: usize) -> (usize, usize) {
    let before = &value[..cursor];
    (
        before.bytes().filter(|b| *b == b'\n').count(),
        before.rsplit('\n').next().unwrap_or("").chars().count(),
    )
}

impl Editor {
    fn event(&mut self, event: &Event, state: &AppState) {
        let page = state.dims.height.saturating_sub(3).max(1);
        if let Event::Key(key) = event {
            if self.markdown && key.modifiers.ctrl && key.code == Key::Char('p') {
                self.preview = !self.preview;
                return;
            }
        }
        if self.preview {
            match event {
                Event::Key(key) if matches!(key.code, Key::Up | Key::PageUp) => {
                    self.scroll =
                        self.scroll
                            .saturating_sub(if key.code == Key::Up { 1 } else { page })
                }
                Event::Key(key) if matches!(key.code, Key::Down | Key::PageDown) => {
                    self.scroll =
                        self.scroll
                            .saturating_add(if key.code == Key::Down { 1 } else { page })
                }
                Event::Mouse(MouseCodeEvent::WheelUp { .. }) => {
                    self.scroll = self.scroll.saturating_sub(3)
                }
                Event::Mouse(MouseCodeEvent::WheelDown { .. }) => {
                    self.scroll = self.scroll.saturating_add(3)
                }
                _ => {}
            }
            return;
        }
        match event {
            Event::Paste(text) => self.insert(text),
            Event::Key(key) => self.edit_key(key, page),
            _ => {}
        }
    }

    fn insert(&mut self, text: &str) {
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
            .collect();
        if self.value.len() + text.len() <= TEXT_LIMIT as usize {
            self.value.insert_str(self.cursor, &text);
            self.cursor += text.len();
        }
    }

    fn edit_key(&mut self, key: &KeyCodeEvent, page: u16) {
        let left = self.value[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let right = self.value[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match key.code {
            Key::Char(ch)
                if !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.super_key =>
            {
                self.insert(&ch.to_string())
            }
            Key::Enter => {
                let newline = if self.original.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                self.insert(newline);
            }
            Key::Tab => self.insert("\t"),
            Key::Left => self.cursor = left,
            Key::Right => self.cursor = right,
            Key::Backspace if left < self.cursor => {
                let left = if self.value[..self.cursor].ends_with("\r\n") {
                    self.cursor - 2
                } else {
                    left
                };
                self.value.replace_range(left..self.cursor, "");
                self.cursor = left;
            }
            Key::Delete if right > self.cursor => {
                let right = if self.value[self.cursor..].starts_with("\r\n") {
                    self.cursor + 2
                } else {
                    right
                };
                self.value.replace_range(self.cursor..right, "");
            }
            Key::Home => self.cursor = self.value[..self.cursor].rfind('\n').map_or(0, |i| i + 1),
            Key::End => {
                self.cursor += self.value[self.cursor..]
                    .find('\n')
                    .unwrap_or(self.value.len() - self.cursor)
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                let (row, col) = dimensions(&self.value, self.cursor);
                let delta = match key.code {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -isize::from(page as i16),
                    _ => page as isize,
                };
                let target = row.saturating_add_signed(delta);
                let mut offset = 0;
                for (index, line) in self.value.split('\n').enumerate() {
                    if index == target {
                        self.cursor =
                            offset + line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
                        return;
                    }
                    offset += line.len() + 1;
                }
                self.cursor = self.value.len();
            }
            _ => {}
        }
        if self.cursor > 0
            && self.value.as_bytes().get(self.cursor) == Some(&b'\n')
            && self.value.as_bytes().get(self.cursor - 1) == Some(&b'\r')
        {
            if key.code == Key::Right {
                self.cursor += 1;
            } else {
                self.cursor -= 1;
            }
        }
    }

    fn render(&self, frame: &mut Frame<'_>, area: Rect, style: Style) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        if self.preview {
            let mut fence = false;
            let lines = self
                .value
                .lines()
                .map(|line| {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("```") {
                        fence = !fence;
                        return Line::raw("");
                    }
                    let safe = files::display(line);
                    if fence {
                        return Line::styled(safe, style.fg(Color::Cyan));
                    }
                    if let Some((hashes, heading)) = safe.split_once(' ') {
                        if !hashes.is_empty()
                            && hashes.len() <= 6
                            && hashes.bytes().all(|b| b == b'#')
                        {
                            return Line::styled(
                                heading.to_owned(),
                                style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                            );
                        }
                    }
                    Line::raw(safe)
                })
                .collect::<Vec<_>>();
            let scroll = self.scroll.min(lines.len().saturating_sub(1) as u16);
            frame.render_widget(
                Paragraph::new(lines)
                    .style(style)
                    .scroll((scroll, 0))
                    .wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        let (row, _) = dimensions(&self.value, self.cursor);
        let before = self.value[..self.cursor].rsplit('\n').next().unwrap_or("");
        let col = editor_line(before).width();
        let top = row.saturating_add(1).saturating_sub(area.height.into());
        let left = col.saturating_add(1).saturating_sub(area.width.into());
        let lines = self
            .value
            .split('\n')
            .skip(top)
            .take(area.height.into())
            .map(|line| Line::raw(editor_line(line)))
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(lines)
                .style(style)
                .scroll((0, left.min(u16::MAX as usize) as u16)),
            area,
        );
        frame.set_cursor(area.x + (col - left) as u16, area.y + (row - top) as u16);
    }
}

fn editor_line(line: &str) -> String {
    files::display(&line.trim_end_matches('\r').replace('\t', "    "))
}

fn image_preview(area: Rect, pixels: &DynamicImage) -> Option<ImagePreview> {
    if area.is_empty() {
        return None;
    }
    let (width, height) = pixels.dimensions();
    let ratio =
        (area.width as f64 / width as f64).min((f64::from(area.height) * 2.0) / height as f64);
    let width = (width as f64 * ratio).round().max(1.0) as u32;
    let height = (height as f64 * ratio).round().max(1.0) as u32;
    let pixels = pixels
        .resize_exact(width, height, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let color = |x, y| {
        let [r, g, b, a] = pixels.get_pixel(x, y).0;
        let blend = |v| ((u16::from(v) * u16::from(a) + 30 * (255 - u16::from(a))) / 255) as u8;
        Color::Rgb(blend(r), blend(g), blend(b))
    };
    let lines = (0..height)
        .step_by(2)
        .map(|y| {
            Line::from(
                (0..width)
                    .map(|x| {
                        Span::styled(
                            "▀",
                            Style::default()
                                .fg(color(x, y))
                                .bg(color(x, (y + 1).min(height - 1))),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let image_area = Rect {
        x: area.x + (area.width - width as u16) / 2,
        y: area.y + (area.height - height.div_ceil(2) as u16) / 2,
        width: width as u16,
        height: height.div_ceil(2) as u16,
    };
    Some(ImagePreview {
        area,
        bounds: image_area,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quickshelf::event::KeyModifiers;

    fn key(code: Key) -> Event {
        Event::Key(KeyCodeEvent {
            code,
            modifiers: KeyModifiers::default(),
        })
    }

    #[test]
    fn edits_unicode_and_preserves_crlf_with_safe_save() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sample.toml");
        fs::write(&path, "é\r\nend").unwrap();
        let mut document = Document::open(&path).unwrap();
        let mut state = AppState::new();
        document.event(&key(Key::Right), &mut state);
        document.event(&key(Key::Enter), &mut state);
        document.event(&Event::Paste("α".into()), &mut state);
        assert!(!document.event(&key(Key::Esc), &mut state));
        assert!(document.dirty());
        document.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "é\r\nα\r\nend");
        document.event(&key(Key::Char('x')), &mut state);
        fs::write(&path, "outside edit").unwrap();
        assert!(document.save().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside edit");
        assert!(!document.event(&key(Key::Esc), &mut state));
        assert!(document.event(&key(Key::Esc), &mut state));
    }

    #[test]
    fn rotates_images_and_keeps_original_and_existing_export() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sample.png");
        DynamicImage::new_rgb8(6, 3).save(&path).unwrap();
        let mut document = Document::open(&path).unwrap();
        document.event(&key(Key::Char('r')), &mut AppState::new());
        document.save().unwrap();
        assert_eq!(image::open(&path).unwrap().dimensions(), (6, 3));
        assert_eq!(
            image::open(temp.path().join("sample.png.edited.png"))
                .unwrap()
                .dimensions(),
            (3, 6)
        );
        document.event(&key(Key::Char('h')), &mut AppState::new());
        assert!(document.save().is_err());
    }
}
