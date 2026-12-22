use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Pane {
    Places,
    Files,
    Details,
}

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub panes: Vec<Pane>,
    pub places_width: u16,
    pub details_width: u16,
    pub show_hidden: bool,
    pub bookmarks: Vec<PathBuf>,
    pub accent: Option<String>,
    pub folder_color: Option<String>,
    pub image_color: Option<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            panes: vec![Pane::Places, Pane::Files, Pane::Details],
            places_width: 16,
            details_width: 20,
            show_hidden: false,
            bookmarks: [
                dirs::home_dir(),
                dirs::desktop_dir(),
                dirs::document_dir(),
                dirs::download_dir(),
            ]
            .into_iter()
            .flatten()
            .filter(|p| p.is_dir())
            .collect(),
            accent: None,
            folder_color: None,
            image_color: None,
        }
    }
}
pub fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("xehfinder/config.toml")
}
impl Config {
    pub fn load() -> io::Result<Self> {
        let config = match fs::read_to_string(path()) {
            Ok(text) => toml::from_str::<Self>(&text).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error),
        };
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> io::Result<()> {
        if !self.panes.contains(&Pane::Files)
            || self
                .panes
                .iter()
                .enumerate()
                .any(|(i, p)| self.panes[..i].contains(p))
            || !(10..=45).contains(&self.places_width)
            || !(10..=45).contains(&self.details_width)
            || [&self.accent, &self.folder_color, &self.image_color]
                .into_iter()
                .flatten()
                .any(|s| hex(s).is_none())
        {
            return Err(io::Error::other(
                "Invalid pane layout, width or color. Use --print-config for defaults.",
            ));
        }
        Ok(())
    }
}
pub fn hex(value: &str) -> Option<Color> {
    let code = value.strip_prefix('#')?;
    if code.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(code, 16).ok()?;
    Some(Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}
pub struct Palette {
    pub accent: Color,
    pub folder: Color,
    pub image: Color,
    pub surface: Color,
    pub text: Color,
}
impl Palette {
    pub fn load(config: &Config) -> Self {
        let kitty = dirs::config_dir()
            .and_then(|p| fs::read_to_string(p.join("kitty/colors.conf")).ok())
            .unwrap_or_default();
        let color = |key, custom: Option<&str>, fallback| {
            custom
                .and_then(hex)
                .or_else(|| {
                    kitty.lines().find_map(|line| {
                        let mut fields = line.split_whitespace();
                        if fields.next()? == key {
                            hex(fields.next()?)
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or(fallback)
        };
        Self {
            accent: color("color4", config.accent.as_deref(), Color::LightCyan),
            folder: color(
                "color11",
                config.folder_color.as_deref(),
                Color::LightYellow,
            ),
            image: color("color2", config.image_color.as_deref(), Color::LightMagenta),
            surface: color("background", None, Color::Rgb(22, 25, 33)),
            text: color("foreground", None, Color::Rgb(232, 236, 246)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_all_pane_orders_and_optional_sections() {
        let choices = [Pane::Files, Pane::Places, Pane::Details];
        for first in choices {
            let config = Config {
                panes: vec![first],
                ..Config::default()
            };
            assert_eq!(config.validate().is_ok(), first == Pane::Files);
            for second in choices {
                let config = Config {
                    panes: vec![first, second],
                    ..Config::default()
                };
                assert_eq!(
                    config.validate().is_ok(),
                    first != second && [first, second].contains(&Pane::Files)
                );
                for third in choices {
                    let config = Config {
                        panes: vec![first, second, third],
                        ..Config::default()
                    };
                    assert_eq!(
                        config.validate().is_ok(),
                        first != second && second != third && third != first
                    );
                }
            }
        }
    }
}
