mod config;
mod conversion;
mod document;
mod file_tools;
mod files;

use config::{Config, Palette, Pane};
use files::Entry;
use quickshelf::{
    components::Input,
    event::{KeyEventCode as Key, MouseButton, MouseCodeEvent},
    state::AppState,
    App, Component, ComponentId, Event, EventOutcome,
};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::{Modifier, Style},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Search,
    Go,
    Folder,
    File,
    Rename,
    Trash,
}
impl Prompt {
    fn label(self) -> &'static str {
        match self {
            Self::Search => "Filter",
            Self::Go => "Go to directory",
            Self::Folder => "New folder",
            Self::File => "New empty file",
            Self::Rename => "Rename",
            Self::Trash => "Move to trash? Type yes",
        }
    }
}
struct Finder {
    directory: PathBuf,
    config: Config,
    palette: Palette,
    entries: Vec<Entry>,
    selected: usize,
    place: usize,
    focus: Pane,
    filter: String,
    prompt: Option<(Prompt, Input)>,
    clipboard: Option<(PathBuf, bool)>,
    history: Vec<PathBuf>,
    document: Option<document::Document>,
    converter: Option<conversion::Dialog>,
    wide: bool,
}
impl Finder {
    fn new(path: PathBuf) -> io::Result<Self> {
        let directory = path.canonicalize()?;
        let config = Config::load()?;
        let palette = Palette::load(&config);
        let entries = files::list(&directory, config.show_hidden)?;
        Ok(Self {
            directory,
            config,
            palette,
            entries,
            selected: 0,
            place: 0,
            focus: Pane::Files,
            filter: String::new(),
            prompt: None,
            clipboard: None,
            history: Vec::new(),
            document: None,
            converter: None,
            wide: false,
        })
    }
    fn navigate(&mut self, path: &Path) -> io::Result<()> {
        let path = path.canonicalize()?;
        let entries = files::list(&path, self.config.show_hidden)?;
        if path != self.directory {
            self.history.push(self.directory.clone());
        }
        self.directory = path;
        self.entries = entries;
        self.selected = 0;
        self.filter.clear();
        self.focus = Pane::Files;
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<()> {
        self.entries = files::list(&self.directory, self.config.show_hidden)?;
        self.selected = self.selected.min(self.visible().len().saturating_sub(1));
        Ok(())
    }
    fn visible(&self) -> Vec<&Entry> {
        let filter = self.filter.to_lowercase();
        self.entries
            .iter()
            .filter(|entry| entry.name.to_lowercase().contains(&filter))
            .collect()
    }
    fn selected(&self) -> io::Result<&Entry> {
        self.visible()
            .get(self.selected)
            .copied()
            .ok_or_else(|| io::Error::other("Select a file or folder."))
    }
    fn activate(&mut self) -> io::Result<()> {
        if self.focus == Pane::Places {
            let target = self
                .config
                .bookmarks
                .get(self.place)
                .cloned()
                .ok_or_else(|| io::Error::other("No bookmark selected."))?;
            return self.navigate(&target);
        }
        let entry = self.selected()?;
        let path = entry.path.clone();
        if entry.folder {
            return self.navigate(&path);
        }
        self.document = Some(document::Document::open(&path)?);
        Ok(())
    }
    fn prompt(&mut self, kind: Prompt) {
        let mut input = Input::new("prompt").placeholder(kind.label());
        input.focused = true;
        self.prompt = Some((kind, input));
    }
    fn confirm(&mut self, kind: Prompt, value: &str) -> io::Result<()> {
        match kind {
            Prompt::Search => {
                self.filter = value.into();
                self.selected = 0;
            }
            Prompt::Go => self.navigate(&self.directory.join(value))?,
            Prompt::Folder => fs::create_dir(files::child(&self.directory, value)?)?,
            Prompt::File => {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(files::child(&self.directory, value)?)?;
            }
            Prompt::Rename => files::transfer(
                &self.selected()?.path,
                &files::child(&self.directory, value)?,
                true,
            )?,
            Prompt::Trash if value == "yes" => files::command(
                "gio",
                &[
                    OsStr::new("trash"),
                    OsStr::new("--"),
                    self.selected()?.path.as_os_str(),
                ],
            )?,
            Prompt::Trash => return Err(io::Error::other("Trash canceled.")),
        }
        self.refresh()
    }
    fn step(&mut self, delta: isize) {
        if self.focus == Pane::Places {
            self.place = self
                .place
                .saturating_add_signed(delta)
                .min(self.config.bookmarks.len().saturating_sub(1));
        } else {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(self.visible().len().saturating_sub(1));
        }
    }
    fn key(&mut self, key: &Key, state: &mut AppState) -> io::Result<()> {
        match key {
            Key::Char('q') => state.running = false,
            Key::Esc => {
                self.filter.clear();
                self.selected = 0;
            }
            Key::F(11) => {
                self.wide = !self.wide;
                self.focus = Pane::Files;
            }
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-10),
            Key::PageDown => self.step(10),
            Key::Enter => self.activate()?,
            Key::Backspace => {
                if let Some(parent) = self.directory.parent().map(Path::to_owned) {
                    self.navigate(&parent)?;
                }
            }
            Key::Left => {
                if let Some(path) = self.history.last().cloned() {
                    self.navigate(&path)?;
                    self.history.truncate(self.history.len().saturating_sub(2));
                }
            }
            Key::Tab
                if !self.wide
                    && state.dims.width >= 64
                    && self.config.panes.contains(&Pane::Places) =>
            {
                self.focus = if self.focus == Pane::Places {
                    Pane::Files
                } else {
                    Pane::Places
                };
            }
            Key::Char('t') => {
                self.converter = Some(conversion::Dialog::file_tools(&self.selected()?.path));
            }
            Key::Char('c') => {
                self.converter = Some(conversion::Dialog::new(&self.selected()?.path)?);
            }
            Key::Char('/') => self.prompt(Prompt::Search),
            Key::Char('g') => self.prompt(Prompt::Go),
            Key::Char('n') => self.prompt(Prompt::Folder),
            Key::Char('N') => self.prompt(Prompt::File),
            Key::Char('r') => {
                self.selected()?;
                self.prompt(Prompt::Rename);
            }
            Key::Delete => {
                self.selected()?;
                self.prompt(Prompt::Trash);
            }
            Key::Char('y' | 'x') => {
                self.clipboard = Some((self.selected()?.path.clone(), *key == Key::Char('x')));
                state.set_message("Use p to paste in the destination.");
            }
            Key::Char('p') => {
                let (source, cut) = self
                    .clipboard
                    .as_ref()
                    .ok_or_else(|| io::Error::other("The clipboard is empty."))?;
                let name = source
                    .file_name()
                    .ok_or_else(|| io::Error::other("Missing source filename."))?;
                files::transfer(source, &self.directory.join(name), *cut)?;
                if *cut {
                    self.clipboard = None;
                }
                self.refresh()?;
            }
            Key::Char('.') => {
                self.config.show_hidden = !self.config.show_hidden;
                self.refresh()?;
            }
            Key::Char('R') => {
                let config = Config::load()?;
                self.palette = Palette::load(&config);
                self.config = config;
                self.place = 0;
                self.focus = Pane::Files;
                self.refresh()?;
            }
            _ => {}
        }
        Ok(())
    }
    fn geometry(&self, area: Rect) -> (std::rc::Rc<[Rect]>, Vec<(Pane, Rect)>) {
        let rows = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(3),
        ])
        .margin(1)
        .split(area);
        let panes: Vec<_> = if self.wide || area.width < 64 {
            vec![Pane::Files]
        } else {
            self.config.panes.clone()
        };
        let widths = panes
            .iter()
            .map(|pane| match pane {
                Pane::Places => Constraint::Percentage(self.config.places_width),
                Pane::Details => Constraint::Percentage(self.config.details_width),
                Pane::Files => Constraint::Min(12),
            })
            .collect::<Vec<_>>();
        let columns = Layout::horizontal(widths).split(rows[1]);
        (
            rows,
            panes.into_iter().zip(columns.iter().copied()).collect(),
        )
    }
    fn draw_list(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        lines: impl Iterator<Item = (String, Style)>,
        selected: usize,
        active: bool,
    ) {
        let start = selected
            .saturating_add(1)
            .saturating_sub(area.height.into());
        for (row, (index, (text, style))) in lines
            .enumerate()
            .skip(start)
            .take(area.height.into())
            .enumerate()
        {
            let style = if index == selected && active {
                style.add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                style
            };
            frame.render_widget(
                Paragraph::new(text).style(style),
                Rect {
                    y: area.y + row as u16,
                    height: 1,
                    ..area
                },
            );
        }
    }
}
impl Component for Finder {
    fn id(&self) -> ComponentId {
        ComponentId::new("finder")
    }
    fn wants_focus(&self) -> bool {
        true
    }
    fn render(&self, frame: &mut Frame<'_>, area: Rect, state: &AppState) {
        let p = &self.palette;
        let style = Style::default().fg(p.text).bg(p.surface);
        frame.render_widget(Block::default().style(style), area);
        if let Some(converter) = &self.converter {
            converter.render(frame, area, state, style);
            return;
        }
        if let Some(document) = &self.document {
            document.render(frame, area, state, style);
            return;
        }
        let (rows, panes) = self.geometry(area);
        frame.render_widget(
            Paragraph::new(format!(
                " XEHfinder   /   {}",
                files::display(&self.directory.to_string_lossy())
            ))
            .style(style.fg(p.accent).add_modifier(Modifier::BOLD)),
            rows[0],
        );
        for (pane, area) in panes {
            let title = match pane {
                Pane::Places => " Places ",
                Pane::Files => " Files ",
                Pane::Details => " Details ",
            };
            let block = Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(style.fg(p.accent));
            let inner = block.inner(area);
            frame.render_widget(block, area);
            match pane {
                Pane::Places => self.draw_list(
                    frame,
                    inner,
                    self.config.bookmarks.iter().map(|path| {
                        (
                            format!(
                                " › {}",
                                files::display(
                                    &path
                                        .file_name()
                                        .unwrap_or(path.as_os_str())
                                        .to_string_lossy()
                                )
                            ),
                            style.fg(p.folder),
                        )
                    }),
                    self.place,
                    self.focus == pane,
                ),
                Pane::Files if self.visible().is_empty() => {
                    frame.render_widget(
                        Paragraph::new(if self.filter.is_empty() {
                            "Empty folder"
                        } else {
                            "No matching files"
                        })
                        .style(style),
                        inner,
                    );
                }
                Pane::Files => self.draw_list(
                    frame,
                    inner,
                    self.visible().iter().map(|entry| {
                        let (label, color) = if entry.folder {
                            ("DIR", p.folder)
                        } else if entry.image {
                            ("IMG", p.image)
                        } else {
                            ("FILE", p.text)
                        };
                        (format!(" {label:<4} {}", entry.name), style.fg(color))
                    }),
                    self.selected,
                    self.focus == pane,
                ),
                Pane::Details => {
                    let detail = self
                        .selected()
                        .ok()
                        .map(|entry| {
                            let size = if entry.folder {
                                "Folder".into()
                            } else {
                                fs::metadata(&entry.path)
                                    .map(|meta| format!("{} bytes", meta.len()))
                                    .unwrap_or_else(|_| "Unavailable".into())
                            };
                            format!(
                                "{}\n\n{size}\n\n{}",
                                entry.name,
                                files::display(&entry.path.to_string_lossy())
                            )
                        })
                        .unwrap_or_default();
                    frame.render_widget(
                        Paragraph::new(detail)
                            .style(style)
                            .wrap(Wrap { trim: true }),
                        inner,
                    );
                }
            }
        }
        if let Some((_, input)) = &self.prompt {
            input.render(frame, rows[2], state);
        } else {
            frame.render_widget(Paragraph::new(if state.message.is_empty() {
                "Enter Open · c Convert · t Tools · F11 Focus files · Tab Places · / Filter · g Go · n/N New · r Rename · y/x/p Copy/Cut/Paste · Del Trash · q Quit"
            } else { &state.message }).wrap(Wrap { trim: true }).style(style), rows[2]);
        }
    }
    fn after_render(&mut self, _: Rect, state: &mut AppState) {
        if let Some(converter) = &mut self.converter {
            converter.update(state);
        }
    }
    fn handle_event(&mut self, event: &Event, state: &mut AppState) -> EventOutcome {
        if let Some(converter) = &mut self.converter {
            if converter.event(event, state) {
                self.converter = None;
                if let Err(error) = self.refresh() {
                    state.set_message(error.to_string());
                }
            }
            return EventOutcome::Consumed;
        }
        if let Some(document) = &mut self.document {
            state.clear_message();
            if document.event(event, state) {
                self.document = None;
                if let Err(error) = self.refresh() {
                    state.set_message(error.to_string());
                }
            }
            return EventOutcome::Consumed;
        }
        state.clear_message();
        if state.dims.width < 64 {
            self.focus = Pane::Files;
        }
        let result = if let Some((kind, input)) = self.prompt.as_mut() {
            match event {
                Event::Key(key) if key.code == Key::Esc => {
                    self.prompt = None;
                    Ok(())
                }
                Event::Key(key) if key.code == Key::Enter => {
                    let (kind, value) = (*kind, input.value.clone());
                    self.prompt = None;
                    self.confirm(kind, &value)
                }
                _ => return input.handle_event(event, state),
            }
        } else {
            match event {
                Event::Key(key) => self.key(&key.code, state),
                Event::Mouse(MouseCodeEvent::WheelUp { .. }) => {
                    self.step(-1);
                    Ok(())
                }
                Event::Mouse(MouseCodeEvent::WheelDown { .. }) => {
                    self.step(1);
                    Ok(())
                }
                Event::Mouse(MouseCodeEvent::Press {
                    button: MouseButton::Left,
                    column,
                    row,
                }) => {
                    let point = Position::new(*column, *row);
                    for (pane, area) in self.geometry(state.dims).1 {
                        let inner = area.inner(ratatui::layout::Margin::new(1, 1));
                        if inner.contains(point) && pane != Pane::Details {
                            let (index, count) = if pane == Pane::Places {
                                (&mut self.place, self.config.bookmarks.len())
                            } else {
                                let count = self.visible().len();
                                (&mut self.selected, count)
                            };
                            let offset =
                                index.saturating_add(1).saturating_sub(inner.height.into());
                            let target = offset + usize::from(*row - inner.y);
                            if target < count {
                                self.focus = pane;
                                *index = target;
                            }
                        }
                    }
                    Ok(())
                }
                _ => return EventOutcome::Ignored,
            }
        };
        if let Err(error) = result {
            state.set_message(error.to_string());
        }
        EventOutcome::Consumed
    }
}
fn main() -> io::Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let [flag, action, source, target, extra @ ..] = args.as_slice() {
        if flag == "--file-tool" && extra.len() <= 1 {
            return file_tools::execute(
                &action.to_string_lossy(),
                Path::new(source),
                Path::new(target),
                &extra
                    .first()
                    .map(|value| value.to_string_lossy())
                    .unwrap_or_default(),
            );
        }
    }
    if let [flag, source, target, options @ ..] = args.as_slice() {
        if flag == "--convert" {
            use std::path::Path;
            if options.len() > 4 {
                return Err(io::Error::other(
                    "Usage: xehfinder --convert INPUT OUTPUT [SIZE [MODE [QUALITY [PAGE]]]]",
                ));
            }
            let target = Path::new(target);
            let format = conversion::extension(target)
                .ok_or_else(|| io::Error::other("Unsupported output extension"))?;
            let option = |index: usize, default: &str| {
                options.get(index).map_or_else(
                    || default.to_owned(),
                    |value| value.to_string_lossy().into_owned(),
                )
            };
            return conversion::convert(
                Path::new(source),
                target,
                &conversion::Options {
                    format: &format,
                    geometry: &option(0, ""),
                    mode: &option(1, "pad"),
                    quality: &option(2, "82"),
                    page: &option(3, "1"),
                },
            );
        }
    }
    if matches!(args.as_slice(), [flag] if flag == "--help") {
        println!("Usage: xehfinder [DIRECTORY | --desktop | --print-config | --version]");
        println!("       xehfinder --convert INPUT OUTPUT [SIZE [MODE [QUALITY [PAGE]]]]");
        println!("       xehfinder --file-tool ACTION INPUT OUTPUT [PAGES_OR_PDF_PATHS]");
        return Ok(());
    }
    if matches!(args.as_slice(), [flag] if flag == "--version") {
        println!("XEHfinder {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if matches!(args.as_slice(), [flag] if flag == "--print-config") {
        print!(
            "{}",
            toml::to_string_pretty(&Config::default()).map_err(io::Error::other)?
        );
        return Ok(());
    }
    if matches!(args.as_slice(), [flag] if flag == "--install-desktop") {
        let data =
            dirs::data_dir().ok_or_else(|| io::Error::other("Missing user data directory"))?;
        for (path, contents) in [
            (
                data.join("icons/hicolor/256x256/apps/xehfinder.png"),
                include_bytes!("../packaging/xehfinder.png").as_slice(),
            ),
            (
                data.join("applications/xehfinder.desktop"),
                include_bytes!("../packaging/xehfinder.desktop").as_slice(),
            ),
        ] {
            let directory = path.parent().expect("data files have a parent directory");
            fs::create_dir_all(directory)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            use std::io::Write;
            file.write_all(contents)?;
            file.persist(path)?;
        }
        return Ok(());
    }
    if matches!(args.as_slice(), [flag] if flag == "--desktop") {
        let directory = dirs::home_dir().map_or_else(std::env::current_dir, Ok)?;
        let executable = std::env::current_exe()?;
        use std::os::unix::process::CommandExt;
        let error = Command::new("kitty")
            .args([
                "--class",
                "xehfinder",
                "--start-as=normal",
                "-o",
                "remember_window_size=no",
                "-o",
                "initial_window_width=112c",
                "-o",
                "initial_window_height=36c",
                "-o",
                "window_padding_width=0",
            ])
            .arg(&executable)
            .arg(&directory)
            .exec();
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
        return Err(Command::new("x-terminal-emulator")
            .arg("-e")
            .arg(executable)
            .arg(directory)
            .exec());
    }
    if args.len() > 1 {
        return Err(io::Error::other("Usage: xehfinder [DIRECTORY]"));
    }
    let directory = args
        .first()
        .map(PathBuf::from)
        .map_or_else(std::env::current_dir, Ok)?;
    let mut app = App::new()?;
    app.add_component(Box::new(Finder::new(directory)?));
    app.run()
}
