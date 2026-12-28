mod config;
mod conversion;
mod document;
mod file_tools;
mod files;
mod selection;
mod ssh;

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
    collections::VecDeque,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Sender},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Search,
    Go,
    Folder,
    File,
    Rename,
    Trash,
    Connect,
    SaveConnection,
    ForgetConnection,
    RemoteDelete,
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
            Self::Connect => "SSH host [remote directory]",
            Self::SaveConnection => "Save SSH connection: host [remote directory]",
            Self::ForgetConnection => "Remove saved SSH connection? Type yes",
            Self::RemoteDelete => "Delete on the SSH server permanently? Type yes",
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
    clipboard: Option<(VecDeque<PathBuf>, bool)>,
    history: Vec<PathBuf>,
    document: Option<document::Document>,
    converter: Option<conversion::Dialog>,
    wide: bool,
    marks: Vec<PathBuf>,
    tools: Option<(usize, Vec<selection::Choice>, usize)>,
    work: Option<std::thread::JoinHandle<io::Result<PathBuf>>>,
    remote: Option<ssh::Location>,
    saved: Vec<ssh::Target>,
    connect: Sender<ssh::Target>,
}
impl Finder {
    fn new(
        path: PathBuf,
        remote: Option<ssh::Location>,
        saved: Vec<ssh::Target>,
        connect: Sender<ssh::Target>,
    ) -> io::Result<Self> {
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
            marks: Vec::new(),
            tools: None,
            work: None,
            remote,
            saved,
            connect,
        })
    }
    fn navigate(&mut self, path: &Path) -> io::Result<()> {
        let path = path.canonicalize()?;
        let entries = files::list(&path, self.config.show_hidden)?;
        if path != self.directory {
            self.history.push(self.directory.clone());
            self.marks.clear();
        }
        self.directory = path;
        self.entries = entries;
        self.selected = 0;
        self.filter.clear();
        self.focus = Pane::Files;
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<()> {
        if let Some(remote) = self.remote_here() {
            remote.ensure_mounted()?;
        }
        self.entries = files::list(&self.directory, self.config.show_hidden)?;
        self.marks
            .retain(|path| self.entries.iter().any(|entry| &entry.path == path));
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
    fn remote_here(&self) -> Option<&ssh::Location> {
        self.remote
            .as_ref()
            .filter(|remote| self.directory.starts_with(&remote.root))
    }

    fn display_path(&self, path: &Path) -> String {
        self.remote
            .as_ref()
            .and_then(|remote| remote.label(path))
            .unwrap_or_else(|| files::display(&path.to_string_lossy()))
    }

    fn delete_prompt(&mut self) {
        self.prompt(if self.remote_here().is_some() {
            Prompt::RemoteDelete
        } else {
            Prompt::Trash
        });
    }

    fn place_count(&self) -> usize {
        self.config.bookmarks.len() + self.saved.len() + 1
    }

    fn selected_connection(&self) -> Option<&ssh::Target> {
        self.place
            .checked_sub(self.config.bookmarks.len())
            .and_then(|index| self.saved.get(index))
    }

    fn request_connection(&self, target: ssh::Target, state: &mut AppState) -> io::Result<()> {
        self.connect.send(target).map_err(io::Error::other)?;
        state.running = false;
        Ok(())
    }

    fn save_connection_prompt(&mut self) {
        let initial = self
            .remote_here()
            .and_then(|remote| remote.target(&self.directory));
        self.prompt(Prompt::SaveConnection);
        if let Some(((_, input), target)) = self.prompt.as_mut().zip(initial) {
            input.value = target.input();
            input.cursor = input.value.len();
        }
    }

    fn activate(&mut self, state: &mut AppState) -> io::Result<()> {
        if self.focus == Pane::Places {
            if let Some(path) = self.config.bookmarks.get(self.place).cloned() {
                return self.navigate(&path);
            }
            if let Some(target) = self.selected_connection().cloned() {
                return self.request_connection(target, state);
            }
            self.save_connection_prompt();
            return Ok(());
        }
        let entry = self.selected()?;
        let path = entry.path.clone();
        let path = if let Some(remote) = self.remote_here() {
            remote.resolve(&path)?
        } else {
            path
        };
        if entry.folder {
            return self.navigate(&path);
        }
        let mut document = document::Document::open(&path)?;
        if self.remote_here().is_some() {
            document.location = Some(self.display_path(&path));
        }
        self.document = Some(document);
        Ok(())
    }
    fn prompt(&mut self, kind: Prompt) {
        let mut input = Input::new("prompt").placeholder(kind.label());
        input.focused = true;
        self.prompt = Some((kind, input));
    }
    fn confirm(&mut self, kind: Prompt, value: &str, state: &mut AppState) -> io::Result<()> {
        if let Some(remote) = self.remote_here() {
            remote.ensure_mounted()?;
        }
        match kind {
            Prompt::Search => {
                self.filter = value.into();
                self.selected = 0;
            }
            Prompt::Go => {
                let input = Path::new(value);
                let path = if let Some(remote) = self.remote_here() {
                    let path = input.strip_prefix("/").map_or_else(
                        |_| self.directory.join(input),
                        |relative| remote.root.join(relative),
                    );
                    remote.resolve(&path)?
                } else {
                    self.directory.join(input)
                };
                self.navigate(&path)?;
            }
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
            Prompt::Trash if value == "yes" => {
                let paths = self.selected_group()?;
                let mut args = vec![OsStr::new("trash"), OsStr::new("--")];
                args.extend(paths.iter().map(|path| path.as_os_str()));
                let result = files::command("gio", &args);
                self.refresh()?;
                result?;
            }
            Prompt::Trash => return Err(io::Error::other("Trash canceled.")),
            Prompt::RemoteDelete if value == "yes" => {
                for path in self.selected_group()? {
                    if let Err(error) = files::remove_entry(&path) {
                        let _ = self.refresh();
                        return Err(error);
                    }
                }
            }
            Prompt::RemoteDelete => return Err(io::Error::other("Deletion canceled.")),
            Prompt::Connect => {
                return self.request_connection(ssh::Target::parse(value)?, state);
            }
            Prompt::SaveConnection => {
                let target = ssh::Target::parse(value)?;
                self.saved = ssh::update_saved(&target, true)?;
                if let Some(index) = self.saved.iter().position(|entry| *entry == target) {
                    self.place = self.config.bookmarks.len() + index;
                    if state.dims.width >= 64
                        && !self.wide
                        && self.config.panes.contains(&Pane::Places)
                    {
                        self.focus = Pane::Places;
                    }
                }
                state.set_message("SSH connection saved in Places.");
                return Ok(());
            }
            Prompt::ForgetConnection if value == "yes" => {
                let target = self
                    .selected_connection()
                    .ok_or_else(|| io::Error::other("Select a saved SSH connection."))?;
                self.saved = ssh::update_saved(target, false)?;
                self.place = self.place.min(self.place_count() - 1);
                state.set_message("Saved SSH connection removed.");
                return Ok(());
            }
            Prompt::ForgetConnection => return Ok(()),
        }
        self.refresh()
    }
    fn step(&mut self, delta: isize) {
        if self.focus == Pane::Places {
            self.place = self
                .place
                .saturating_add_signed(delta)
                .min(self.place_count() - 1);
        } else {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(self.visible().len().saturating_sub(1));
        }
    }
    fn selected_group(&self) -> io::Result<Vec<PathBuf>> {
        if self.marks.is_empty() {
            Ok(vec![self.selected()?.path.clone()])
        } else {
            Ok(self.marks.clone())
        }
    }

    fn open_tools(&mut self) -> io::Result<()> {
        let paths = self.selected_group()?;
        if let Some(remote) = self.remote_here() {
            for path in &paths {
                remote.resolve(path)?;
            }
        }
        let actions = selection::choices(&paths, self.remote_here().is_some());
        if actions.is_empty() {
            return Err(io::Error::other("No file tools apply to this selection."));
        }
        self.tools = Some((paths.len(), actions, 0));
        Ok(())
    }

    fn toggle_mark(&mut self) -> io::Result<()> {
        let path = self.selected()?.path.clone();
        if let Some(index) = self.marks.iter().position(|marked| marked == &path) {
            self.marks.remove(index);
        } else if self
            .marks
            .first()
            .is_some_and(|first| first.is_dir() != path.is_dir())
        {
            return Err(io::Error::other("Select files or folders as one group."));
        } else if path.is_file() || path.is_dir() || path.is_symlink() {
            self.marks.push(path);
        }
        Ok(())
    }

    fn tools_key(&mut self, key: &Key, state: &mut AppState) -> io::Result<()> {
        let (_, actions, cursor) = self.tools.as_mut().expect("open tools menu");
        match key {
            Key::Up => *cursor = cursor.saturating_sub(1),
            Key::Down => *cursor = (*cursor + 1).min(actions.len() - 1),
            Key::Home => *cursor = 0,
            Key::End => *cursor = actions.len() - 1,
            Key::Esc => self.tools = None,
            Key::Enter => {
                let choice = &actions[*cursor];
                let action = choice.action;
                let paths = choice.paths.clone();
                self.tools = None;
                match action {
                    selection::Action::Copy | selection::Action::Cut => {
                        self.clipboard = Some((
                            paths.iter().cloned().collect(),
                            action == selection::Action::Cut,
                        ));
                        state.set_message("Use p to paste in the destination.");
                    }
                    selection::Action::Trash => self.delete_prompt(),
                    selection::Action::Configure(tool) => {
                        self.converter = Some(if tool == "convert" {
                            conversion::Dialog::new(&paths[0])?
                        } else {
                            conversion::Dialog::file_tools_with_action(&paths[0], tool)
                        });
                    }
                    _ => {
                        let directory = self.directory.clone();
                        self.work = Some(std::thread::spawn(move || {
                            selection::run(&directory, &paths, action)
                        }));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn tool_area(area: Rect) -> Rect {
        let width = (area.width / 2).max(36).min(area.width);
        Rect {
            x: area.right().saturating_sub(width),
            width,
            ..area
        }
    }

    fn key(&mut self, key: &Key, state: &mut AppState) -> io::Result<()> {
        match key {
            Key::Char('q') => state.running = false,
            Key::Char('S') if self.remote.is_some() => state.running = false,
            Key::Char('s') => {
                if let Some(remote) = &self.remote {
                    let root = remote.resolve(&remote.root)?;
                    self.navigate(&root)?;
                } else {
                    self.prompt(Prompt::Connect);
                }
            }
            Key::Char('a') => self.save_connection_prompt(),
            Key::Esc => {
                self.marks.clear();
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
            Key::Enter => self.activate(state)?,
            Key::Backspace => {
                if self
                    .remote_here()
                    .is_some_and(|remote| self.directory == remote.root)
                {
                    return Ok(());
                }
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
            Key::Char('t') => self.open_tools()?,
            Key::Char(' ') if self.focus == Pane::Files => self.toggle_mark()?,
            Key::Char('c') if !self.marks.is_empty() => self.open_tools()?,
            Key::Char('c') => {
                if let Some(remote) = self.remote_here() {
                    remote.resolve(&self.selected()?.path)?;
                }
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
                if self.focus == Pane::Places {
                    if self.selected_connection().is_some() {
                        self.prompt(Prompt::ForgetConnection);
                    }
                } else {
                    self.selected()?;
                    self.delete_prompt();
                }
            }
            Key::Char('y' | 'x') => {
                self.clipboard = Some((self.selected_group()?.into(), *key == Key::Char('x')));
                state.set_message("Use p to paste in the destination.");
            }
            Key::Char('p') => {
                if let Some(remote) = self.remote_here() {
                    remote.ensure_mounted()?;
                }
                let remote = self.remote.as_ref();
                let into_ssh = self.remote_here().is_some();
                let transfer = |source: &Path, target: &Path, cut| {
                    if remote.is_some_and(|remote| source.starts_with(&remote.root) != into_ssh) {
                        files::transfer_ssh(source, target, cut)
                    } else {
                        files::transfer(source, target, cut)
                    }
                };
                let (sources, cut) = self
                    .clipboard
                    .as_mut()
                    .ok_or_else(|| io::Error::other("The clipboard is empty."))?;
                let targets = sources
                    .iter()
                    .map(|source| {
                        if let Some(remote) = self
                            .remote
                            .as_ref()
                            .filter(|remote| source.starts_with(&remote.root))
                        {
                            remote.ensure_mounted()?;
                        }
                        let name = source
                            .file_name()
                            .ok_or_else(|| io::Error::other("Missing source filename."))?;
                        let target = self.directory.join(name);
                        match target.symlink_metadata() {
                            Ok(_) => Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                format!(
                                    "{} already exists.",
                                    files::display(&name.to_string_lossy())
                                ),
                            )),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
                            Err(error) => Err(error),
                        }
                    })
                    .collect::<io::Result<Vec<_>>>()?;
                let result = if *cut {
                    targets.iter().try_for_each(|target| {
                        let source = sources.front().expect("one source per target");
                        transfer(source, target, true)?;
                        sources.pop_front();
                        Ok::<(), io::Error>(())
                    })
                } else {
                    sources
                        .iter()
                        .zip(&targets)
                        .try_for_each(|(source, target)| transfer(source, target, false))
                };
                if *cut && sources.is_empty() {
                    self.clipboard = None;
                }
                self.refresh()?;
                result?;
                state.set_message(format!("Pasted {} item(s).", targets.len()));
            }
            Key::Char('.') => {
                self.config.show_hidden = !self.config.show_hidden;
                self.refresh()?;
            }
            Key::F(5) => self.refresh()?,
            Key::Char('R') => {
                let config = Config::load()?;
                self.saved = ssh::saved_connections()?;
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
    fn rows(area: Rect) -> std::rc::Rc<[Rect]> {
        Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(3),
        ])
        .margin(1)
        .split(area)
    }

    fn geometry(&self, area: Rect) -> (std::rc::Rc<[Rect]>, Vec<(Pane, Rect)>) {
        let rows = Self::rows(area);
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
        if let Some(document) = &self.document {
            document.render(frame, area, state, style);
            return;
        }
        let (rows, panes) = self.geometry(area);
        frame.render_widget(
            Paragraph::new(format!(
                " XEHfinder   /   {}",
                self.display_path(&self.directory)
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
                    self.config
                        .bookmarks
                        .iter()
                        .map(|path| {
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
                        })
                        .chain(self.saved.iter().map(|target| {
                            (format!(" › {}", target.sidebar_label()), style.fg(p.accent))
                        }))
                        .chain(std::iter::once((" + Save SSH".into(), style.fg(p.accent)))),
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
                        let marked = if self.marks.contains(&entry.path) {
                            "[x]"
                        } else {
                            "   "
                        };
                        (
                            format!(" {marked} {label:<4} {}", entry.name),
                            style.fg(color),
                        )
                    }),
                    self.selected,
                    self.focus == pane,
                ),
                Pane::Details => {
                    let detail = if let (Pane::Places, Some(target)) =
                        (self.focus, self.selected_connection())
                    {
                        format!("{}\n\nEnter Connect\nDel Remove saved", target.input())
                    } else {
                        self.selected()
                            .ok()
                            .map(|entry| {
                                let size = if entry.folder {
                                    "Folder".into()
                                } else {
                                    entry
                                        .size
                                        .map(|size| format!("{size} bytes"))
                                        .unwrap_or_else(|| "Unavailable".into())
                                };
                                format!(
                                    "{}\n\n{size}\n\n{}",
                                    entry.name,
                                    self.display_path(&entry.path)
                                )
                            })
                            .unwrap_or_default()
                    };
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
                if self.remote.is_some() {
                    "Enter Open · t Tools · / Filter · y/x/p Copy/Cut/Paste · s SSH root · a Save SSH · S Disconnect · F5 Refresh"
                } else {
                    "Enter Open · Space Mark · t Tools · Tab Places · / Filter · y/x/p Copy/Cut/Paste · s Connect SSH · a Save SSH · F5 Refresh · q Quit"
                }
            } else { &state.message }).wrap(Wrap { trim: true }).style(style), rows[2]);
        }
        if let Some((count, actions, cursor)) = &self.tools {
            let area = Self::tool_area(rows[1]);
            let panel = Block::default()
                .title(format!(" File tools · {count} selected "))
                .borders(Borders::ALL)
                .style(style);
            let inner = panel.inner(area);
            frame.render_widget(ratatui::widgets::Clear, area);
            frame.render_widget(panel, area);
            self.draw_list(
                frame,
                inner,
                actions.iter().map(|action| {
                    let label = if self.remote_here().is_some()
                        && action.action == selection::Action::Trash
                    {
                        "Delete permanently on SSH server".into()
                    } else {
                        action.label(*count)
                    };
                    (label, style)
                }),
                *cursor,
                true,
            );
        } else if let Some(converter) = &self.converter {
            let area = Self::tool_area(area);
            frame.render_widget(ratatui::widgets::Clear, area);
            frame.render_widget(Block::default().style(style), area);
            converter.render(frame, area, state, style);
        }
    }
    fn after_render(&mut self, _: Rect, state: &mut AppState) {
        if state.remove_shared("refresh-ssh-sidebar").is_some() {
            match ssh::saved_connections() {
                Ok(saved) => {
                    self.saved = saved;
                    self.place = self.place.min(self.place_count() - 1);
                }
                Err(error) => state.set_message(error.to_string()),
            }
        }
        if self.work.as_ref().is_some_and(|job| job.is_finished()) {
            if let Some(job) = self.work.take() {
                let message = match job.join() {
                    Ok(Ok(path)) => {
                        self.marks.clear();
                        let _ = self.refresh();
                        format!("Saved {}", files::display(&path.to_string_lossy()))
                    }
                    Ok(Err(error)) => error.to_string(),
                    Err(_) => "File tool stopped.".into(),
                };
                state.set_message(message);
            }
        }
        if let Some(converter) = &mut self.converter {
            converter.update(state);
        }
    }
    fn handle_event(&mut self, event: &Event, state: &mut AppState) -> EventOutcome {
        if self.work.is_some() {
            return EventOutcome::Consumed;
        }
        if let Some((_, actions, cursor)) = &mut self.tools {
            let key = match event {
                Event::Key(key) => key.code.clone(),
                Event::Mouse(MouseCodeEvent::WheelUp { .. }) => Key::Up,
                Event::Mouse(MouseCodeEvent::WheelDown { .. }) => Key::Down,
                Event::Mouse(MouseCodeEvent::Press {
                    button: MouseButton::Left,
                    column,
                    row,
                }) => {
                    let inner = Self::tool_area(Self::rows(state.dims)[1])
                        .inner(ratatui::layout::Margin::new(1, 1));
                    if !inner.contains(Position::new(*column, *row)) {
                        return EventOutcome::Consumed;
                    }
                    let offset = cursor.saturating_add(1).saturating_sub(inner.height.into());
                    let target = offset + usize::from(*row - inner.y);
                    if target >= actions.len() {
                        return EventOutcome::Consumed;
                    }
                    *cursor = target;
                    Key::Enter
                }
                _ => return EventOutcome::Consumed,
            };
            state.clear_message();
            if let Err(error) = self.tools_key(&key, state) {
                state.set_message(error.to_string());
            }
            if self.work.is_some() {
                state.set_message("Working on the selected files…");
            }
            return EventOutcome::Consumed;
        }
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
                    self.confirm(kind, &value, state)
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
                    button: button @ (MouseButton::Left | MouseButton::Right),
                    column,
                    row,
                }) => {
                    let point = Position::new(*column, *row);
                    for (pane, area) in self.geometry(state.dims).1 {
                        let inner = area.inner(ratatui::layout::Margin::new(1, 1));
                        if inner.contains(point) && pane != Pane::Details {
                            let place_count = self.place_count();
                            let (index, count) = if pane == Pane::Places {
                                (&mut self.place, place_count)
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
                                if *button == MouseButton::Left
                                    && pane == Pane::Places
                                    && target >= self.config.bookmarks.len()
                                {
                                    if let Err(error) = self.activate(state) {
                                        state.set_message(error.to_string());
                                    }
                                    return EventOutcome::Consumed;
                                }
                                if *button == MouseButton::Right && pane == Pane::Files {
                                    return match self.open_tools() {
                                        Ok(()) => EventOutcome::Consumed,
                                        Err(error) => {
                                            state.set_message(error.to_string());
                                            EventOutcome::Consumed
                                        }
                                    };
                                }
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
fn browse(directory: PathBuf, remote: Option<ssh::Location>) -> io::Result<Option<ssh::Target>> {
    let mut app = App::new()?;
    let (connect, request) = mpsc::channel();
    let saved = match ssh::saved_connections() {
        Ok(saved) => saved,
        Err(error) => {
            app.state
                .set_message(format!("Could not load saved SSH connections: {error}"));
            Vec::new()
        }
    };
    let in_ssh = remote.is_some();
    app.add_component(Box::new(Finder::new(directory, remote, saved, connect)?));
    loop {
        app.run()?;
        let Ok(target) = request.try_recv() else {
            return Ok(None);
        };
        if in_ssh {
            return Ok(Some(target));
        }
        let message = match browse_ssh(target) {
            Ok(()) => "SSH session disconnected.".into(),
            Err(error) => files::display(&error.to_string()),
        };
        app.renderer = quickshelf::renderer::Renderer::new()?;
        app.state.set_shared("refresh-ssh-sidebar", true.into());
        app.state.set_message(message);
    }
}

fn browse_ssh(mut target: ssh::Target) -> io::Result<()> {
    loop {
        let mount = ssh::Mount::connect(target)?;
        let Some(next) = browse(mount.location.root.clone(), Some(mount.location.clone()))? else {
            return Ok(());
        };
        target = next;
    }
}

fn main() -> io::Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|flag| flag == "--ssh") {
        return match args.as_slice() {
            [_, host] => browse_ssh(ssh::Target::new(host.to_str().unwrap_or_default(), "/")?),
            [_, host, directory] => {
                let directory = directory
                    .to_str()
                    .ok_or_else(|| io::Error::other("Use a UTF-8 remote directory."))?;
                browse_ssh(ssh::Target::new(
                    host.to_str().unwrap_or_default(),
                    directory,
                )?)
            }
            _ => Err(io::Error::other(
                "Usage: xehfinder --ssh [USER@]HOST [REMOTE_DIRECTORY]",
            )),
        };
    }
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
        println!("       xehfinder --ssh [USER@]HOST [REMOTE_DIRECTORY]");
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
    browse(directory, None).map(|_| ())
}
