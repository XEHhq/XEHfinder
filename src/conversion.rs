use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub const RASTER: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "avif", "heic", "gif", "bmp", "tif", "tiff", "ico", "ppm",
];

pub struct Options<'a> {
    pub format: &'a str,
    pub geometry: &'a str,
    pub mode: &'a str,
    pub quality: &'a str,
    pub page: &'a str,
}

pub(crate) fn failure(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

pub fn extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    (RASTER.contains(&ext.as_str()) || ext == "pdf").then_some(ext)
}

fn coder(ext: &str) -> &str {
    match ext {
        "jpg" => "jpeg",
        "tif" => "tiff",
        _ => ext,
    }
}

pub(crate) fn run(program: &str, args: &[OsString]) -> io::Result<Output> {
    let output = Command::new("timeout")
        .args(["--kill-after=2s", "45s", program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(output);
    }
    if output.status.code() == Some(127) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Install {program} to use this conversion."),
        ));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail: String = crate::files::display(stderr.trim())
        .chars()
        .take(350)
        .collect();
    Err(failure(if detail.is_empty() {
        format!("{program}: {}", output.status)
    } else {
        detail
    }))
}

fn magick(input: &str, args: &[OsString]) -> io::Result<Output> {
    let flags = [
        "-limit", "width", "8192", "-limit", "height", "8192", "-limit", "area", "64MP", "-limit",
        "memory", "256MiB", "-limit", "map", "512MiB", "-limit", "disk", "512MiB", "-limit",
        "thread", "2",
    ];
    let all = flags
        .into_iter()
        .map(OsString::from)
        .chain([input.into(), "-auto-orient".into()])
        .chain(args.iter().cloned())
        .collect::<Vec<_>>();
    run("magick", &all).or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            run("convert", &all).map_err(|other| {
                if other.kind() == io::ErrorKind::NotFound {
                    failure("Install ImageMagick to convert images.")
                } else {
                    other
                }
            })
        } else {
            Err(error)
        }
    })
}

fn size(value: &str, input: &str) -> io::Result<Option<(u32, u32)>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let ratio = value.contains(':');
    let (w, h) = value
        .split_once(if ratio { ':' } else { 'x' })
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .filter(|&(w, h)| (1..=8192).contains(&w) && (1..=8192).contains(&h))
        .ok_or_else(|| failure("Enter dimensions as 1280x720 or a ratio as 16:9."))?;
    if !ratio {
        return Ok(Some((w, h)));
    }
    let result = magick(input, &["-format".into(), "%w %h".into(), "info:".into()])?;
    let output = String::from_utf8_lossy(&result.stdout);
    let mut parts = output
        .split_whitespace()
        .filter_map(|part| part.parse::<u32>().ok());
    let (width, height) = parts
        .next()
        .zip(parts.next())
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| failure("The image size could not be read."))?;
    let scale = (f64::from(width) / f64::from(w)).min(f64::from(height) / f64::from(h));
    Ok(Some((
        (f64::from(w) * scale).round().max(1.0) as u32,
        (f64::from(h) * scale).round().max(1.0) as u32,
    )))
}

pub fn convert(source: &Path, target: &Path, options: &Options<'_>) -> io::Result<()> {
    let input_ext = extension(source).ok_or_else(|| failure("Select a raster image or PDF."))?;
    let format = options.format.trim().to_ascii_lowercase();
    if !RASTER.contains(&format.as_str()) && format != "pdf" {
        return Err(failure("Choose a supported raster format or PDF."));
    }
    if input_ext == "pdf" && format == "pdf" {
        return Err(failure("Choose an image format for PDF pages."));
    }
    if extension(target).as_deref().map(coder) != Some(coder(&format)) {
        return Err(failure(
            "The output extension must match the chosen format.",
        ));
    }
    if target.symlink_metadata().is_ok() {
        return Err(failure(
            "The output already exists. Choose a new file name.",
        ));
    }
    let quality = options
        .quality
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|q| (1..=100).contains(q))
        .ok_or_else(|| failure("Quality must be between 1 and 100."))?;
    let page = options
        .page
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(|| failure("Page starts at 1."))?;
    let mode = options.mode.trim();
    if !["fit", "crop", "pad", "stretch"].contains(&mode) {
        return Err(failure("Choose fit, crop, pad, or stretch."));
    }
    let metadata = fs::metadata(source)?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 * 1024 {
        return Err(failure("Conversion requires a regular file up to 256 MiB."));
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let work = tempfile::tempdir_in(parent.canonicalize()?)?;
    let input = work.path().join(format!("input.{input_ext}"));
    fs::copy(source, &input)?;
    let image_input = if input_ext == "pdf" {
        let base = work.path().join("page");
        run(
            "pdftoppm",
            &[
                "-f".into(),
                page.to_string().into(),
                "-l".into(),
                page.to_string().into(),
                "-scale-to".into(),
                "4096".into(),
                "-singlefile".into(),
                "-png".into(),
                input.into_os_string(),
                base.as_os_str().into(),
            ],
        )?;
        format!("png:{}", base.with_extension("png").display())
    } else {
        format!("{}:{}[0]", coder(&input_ext), input.display())
    };

    let mut args = vec![OsString::from("-strip")];
    if let Some((w, h)) = size(options.geometry, &image_input)? {
        let geometry = format!("{w}x{h}");
        let resize = match mode {
            "crop" => format!("{geometry}^"),
            "stretch" => format!("{geometry}!"),
            _ => geometry.clone(),
        };
        args.extend(["-resize".into(), resize.into()]);
        if matches!(mode, "pad" | "crop") {
            args.extend([
                "-background".into(),
                "white".into(),
                "-gravity".into(),
                "center".into(),
                "-extent".into(),
                geometry.into(),
            ]);
        }
    }
    if format == "png" {
        args.extend([
            "-define".into(),
            format!("png:compression-level={}", 9 - (quality - 1) / 13).into(),
        ]);
    } else {
        args.extend(["-quality".into(), quality.to_string().into()]);
    }
    let output = work.path().join("output");
    if format == "pdf" {
        let jpeg = work.path().join("page.jpg");
        args.extend([
            "-background".into(),
            "white".into(),
            "-alpha".into(),
            "remove".into(),
            "-colorspace".into(),
            "sRGB".into(),
            "-type".into(),
            "TrueColor".into(),
            format!("jpeg:{}", jpeg.display()).into(),
        ]);
        magick(&image_input, &args)?;
        image_pdf(&jpeg, &output)?;
    } else {
        args.push(format!("{}:{}", coder(&format), output.display()).into());
        magick(&image_input, &args)?;
    }
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        &output,
        fs::Permissions::from_mode(metadata.permissions().mode() & 0o666),
    )?;
    // The hard link provides an atomic no-overwrite publish on the destination filesystem.
    fs::hard_link(output, target)?;
    Ok(())
}

fn image_pdf(jpeg: &Path, output: &Path) -> io::Result<()> {
    let jpeg_bytes = fs::read(jpeg)?;
    let (width, height) = image::image_dimensions(jpeg).map_err(io::Error::other)?;
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |number: u8, body: &[u8]| -> io::Result<()> {
        offsets.push(out.len());
        writeln!(out, "{number} 0 obj")?;
        out.extend_from_slice(body);
        writeln!(out, "\nendobj")
    };
    object(1, b"<< /Type /Catalog /Pages 2 0 R >>")?;
    object(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")?;
    object(3, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << /Image 4 0 R >> >> /Contents 5 0 R >>").as_bytes())?;
    let mut stream = format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n", jpeg_bytes.len()).into_bytes();
    stream.extend_from_slice(&jpeg_bytes);
    stream.extend_from_slice(b"\nendstream");
    object(4, &stream)?;
    let paint = format!("q {width} 0 0 {height} 0 0 cm /Image Do Q");
    object(
        5,
        format!("<< /Length {} >>\nstream\n{paint}\nendstream", paint.len()).as_bytes(),
    )?;
    let xref = out.len();
    writeln!(out, "xref\n0 6\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    writeln!(
        out,
        "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    fs::write(output, out)
}

use quickshelf::{
    components::Input, event::KeyEventCode as Key, state::AppState, Component, Event,
};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    widgets::Paragraph,
    Frame,
};

const FIELDS: [&str; 6] = [
    "Format",
    "Output name",
    "Dimensions or ratio",
    "Resize mode",
    "Quality",
    "PDF page",
];

pub struct Dialog {
    source: PathBuf,
    fields: Vec<Input>,
    labels: &'static [&'static str],
    file_tools: bool,
    selected: usize,
    job: Option<std::thread::JoinHandle<io::Result<PathBuf>>>,
}

impl Dialog {
    pub fn new(source: &Path) -> io::Result<Self> {
        let ext = extension(source).ok_or_else(|| failure("Select a raster image or PDF."))?;
        if !source.is_file() {
            return Err(failure("Select a raster image or PDF file."));
        }
        let defaults = [
            if ext == "pdf" { "png" } else { "webp" },
            "",
            "",
            "pad",
            "82",
            "1",
        ];
        Ok(Self::form(source, &FIELDS, &defaults, false))
    }

    pub fn file_tools(source: &Path) -> Self {
        const TOOL_FIELDS: &[&str] = &[
            "Action",
            "Output name",
            "Pages, PDF paths, or audio bitrate",
        ];
        let default = match source
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("pdf") => "merge",
            Some("gz")
                if !source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".tar.gz") =>
            {
                "gunzip"
            }
            Some("zip" | "tar" | "gz" | "xz" | "bz2" | "tgz") => "unpack",
            _ if crate::file_tools::is_media(source) => "mp3",
            Some("csv" | "tsv") => "json",
            Some("json") => "csv",
            _ => "zip",
        };
        Self::form(source, TOOL_FIELDS, &[default, "", ""], true)
    }

    fn form(
        source: &Path,
        labels: &'static [&'static str],
        defaults: &[&str],
        file_tools: bool,
    ) -> Self {
        let mut fields = labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let placeholder = match (file_tools, index) {
                    (_, 1) => "Automatic name",
                    (true, 2) => "3,1-2 or second.pdf | third.pdf",
                    (false, 2) => "Keep size, 1280x720, or 16:9",
                    _ => "",
                };
                let mut input = Input::new(*label).placeholder(placeholder);
                input.value = defaults[index].into();
                input.cursor = input.value.len();
                input
            })
            .collect::<Vec<_>>();
        fields[0].focused = true;
        Self {
            source: source.to_owned(),
            fields,
            labels,
            file_tools,
            selected: 0,
            job: None,
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, state: &AppState, style: Style) {
        let rows = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(if self.file_tools { 5 } else { 2 }),
        ])
        .split(area);
        frame.render_widget(
            Paragraph::new(format!(
                "{} · {}",
                if self.file_tools {
                    "File tools"
                } else {
                    "Convert"
                },
                crate::files::display(
                    &self
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                )
            ))
            .style(style.add_modifier(Modifier::BOLD)),
            rows[0],
        );
        let max_rows = usize::from(rows[1].height / 4).max(1);
        let start = self.selected.saturating_add(1).saturating_sub(max_rows);
        for (row, index) in (start..self.labels.len()).take(max_rows).enumerate() {
            let y = rows[1].y + row as u16 * 4;
            let available = rows[1].bottom().saturating_sub(y);
            if available == 0 {
                break;
            }
            let label = if index == self.selected {
                format!("› {}", self.labels[index])
            } else {
                self.labels[index].into()
            };
            frame.render_widget(
                Paragraph::new(label).style(style),
                Rect {
                    y,
                    height: 1,
                    ..rows[1]
                },
            );
            self.fields[index].render(
                frame,
                Rect {
                    y: y + 1,
                    height: (available - 1).min(3),
                    ..rows[1]
                },
                state,
            );
        }
        let text = if self.job.is_some() {
            "Converting…"
        } else if state.message.is_empty() && self.file_tools {
            "Tab Next · Ctrl+S Run · Esc Back
PDF: merge, pages, split, text, info
Archives: zip, tar, unpack, list, gzip, gunzip
Audio: mp3, wav, flac, opus, m4a
Tables: csv, tsv, json"
        } else if state.message.is_empty() {
            "Tab Next · Ctrl+S Convert · Esc Back   |   fit / crop / pad / stretch\nFormats: PNG JPEG WebP AVIF HEIC GIF BMP TIFF ICO PPM PDF"
        } else {
            &state.message
        };
        frame.render_widget(Paragraph::new(text).style(style), rows[2]);
    }

    pub fn event(&mut self, event: &Event, state: &mut AppState) -> bool {
        if self.job.is_some() {
            return false;
        }
        match event {
            Event::Key(key) if key.code == Key::Esc => return true,
            Event::Key(key)
                if matches!(key.code, Key::Tab | Key::BackTab | Key::Up | Key::Down) =>
            {
                self.fields[self.selected].focused = false;
                let step = if matches!(key.code, Key::BackTab | Key::Up) {
                    self.fields.len() - 1
                } else {
                    1
                };
                self.selected = (self.selected + step) % self.fields.len();
                self.fields[self.selected].focused = true;
            }
            Event::Key(key) if key.modifiers.ctrl && key.code == Key::Char('s') => {
                let source = self.source.clone();
                let values = self
                    .fields
                    .iter()
                    .map(|input| input.value.trim().to_owned())
                    .collect::<Vec<_>>();
                let file_tools = self.file_tools;
                self.job = Some(std::thread::spawn(move || {
                    let parent = source
                        .parent()
                        .ok_or_else(|| failure("Missing source directory"))?;
                    if file_tools {
                        let [action, name, argument] = values.as_slice() else {
                            unreachable!("file tools form")
                        };
                        let action = action.to_ascii_lowercase();
                        let name = if name.is_empty() {
                            crate::file_tools::default_output(&source, &action)?
                        } else {
                            name.clone()
                        };
                        let target = crate::files::child(parent, &name)?;
                        crate::file_tools::execute(&action, &source, &target, argument)?;
                        return Ok(target);
                    }
                    let [format, name, geometry, mode, quality, page] = values.as_slice() else {
                        unreachable!("conversion form")
                    };
                    if !RASTER.contains(&format.to_ascii_lowercase().as_str())
                        && !format.eq_ignore_ascii_case("pdf")
                    {
                        return Err(failure("Choose a supported raster format or PDF."));
                    }
                    let name = if name.is_empty() {
                        format!(
                            "{}.converted.{}",
                            source.file_stem().unwrap_or_default().to_string_lossy(),
                            format.to_ascii_lowercase()
                        )
                    } else {
                        name.clone()
                    };
                    let target = crate::files::child(parent, &name)?;
                    convert(
                        &source,
                        &target,
                        &Options {
                            format,
                            geometry,
                            mode,
                            quality,
                            page,
                        },
                    )?;
                    Ok(target)
                }));
            }
            _ => {
                self.fields[self.selected].handle_event(event, state);
            }
        }
        false
    }

    pub fn update(&mut self, state: &mut AppState) {
        if self.job.as_ref().is_some_and(|job| job.is_finished()) {
            let job = self.job.take().expect("completed job");
            state.set_message(match job.join() {
                Ok(Ok(path)) => format!(
                    "Saved {} ({} bytes)",
                    crate::files::display(&path.to_string_lossy()),
                    fs::metadata(&path).map_or(0, |metadata| metadata.len())
                ),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "Conversion worker stopped.".into(),
            });
        }
    }
}
