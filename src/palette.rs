use std::env;

use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    Ansi256,
    Monochrome,
}

pub fn detect() -> ColorMode {
    detect_with(|name| env::var(name).ok())
}

fn detect_with(env: impl Fn(&str) -> Option<String>) -> ColorMode {
    let is_set = |name| env(name).is_some_and(|value| !value.is_empty());
    if is_set("NO_COLOR") {
        ColorMode::Monochrome
    } else if is_set("WT_SESSION") {
        ColorMode::TrueColor
    } else {
        match env("COLORTERM").as_deref() {
            Some("truecolor" | "24bit") => ColorMode::TrueColor,
            _ => ColorMode::Ansi256,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub registro: Color,
    pub slots: Color,
    pub service: Color,
    pub focus: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
}

impl Palette {
    pub fn new(mode: ColorMode) -> Self {
        let color = |rgb, index| match mode {
            ColorMode::TrueColor => Color::from_u32(rgb),
            ColorMode::Ansi256 => Color::Indexed(index),
            ColorMode::Monochrome => Color::Reset,
        };
        Self {
            text: color(0xc8d3f5, 189),
            muted: color(0x7f88b0, 103),
            border: color(0x545c7e, 60),
            registro: color(0x82aaff, 111),
            slots: color(0xc099ff, 141),
            service: color(0x4fd6be, 79),
            focus: color(0x86e1fc, 81),
            success: color(0x7bd88f, 78),
            warning: color(0xf2cc60, 221),
            error: color(0xff3b4e, 196),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(variables: &[(&str, &str)]) -> ColorMode {
        detect_with(|name| {
            let (_, value) = variables.iter().find(|(key, _)| *key == name)?;
            Some(value.to_string())
        })
    }

    #[test]
    fn detects_color_mode_from_environment() {
        for (variables, expected) in [
            (&[][..], ColorMode::Ansi256),
            (&[("COLORTERM", "truecolor")], ColorMode::TrueColor),
            (&[("COLORTERM", "24bit")], ColorMode::TrueColor),
            (&[("COLORTERM", "yes")], ColorMode::Ansi256),
            (&[("WT_SESSION", "id")], ColorMode::TrueColor),
            (&[("WT_SESSION", "")], ColorMode::Ansi256),
            (&[("NO_COLOR", "1")], ColorMode::Monochrome),
            (&[("NO_COLOR", "")], ColorMode::Ansi256),
            (
                &[("NO_COLOR", "1"), ("COLORTERM", "truecolor")],
                ColorMode::Monochrome,
            ),
            (
                &[("NO_COLOR", "1"), ("WT_SESSION", "id")],
                ColorMode::Monochrome,
            ),
        ] {
            assert_eq!(detected(variables), expected, "{variables:?}");
        }
    }

    #[test]
    fn builds_exact_truecolor_ansi256_and_monochrome_palettes() {
        let truecolor = Palette::new(ColorMode::TrueColor);
        assert_eq!(truecolor.text, Color::from_u32(0xc8d3f5));
        assert_eq!(truecolor.muted, Color::from_u32(0x7f88b0));
        assert_eq!(truecolor.border, Color::from_u32(0x545c7e));
        assert_eq!(truecolor.registro, Color::from_u32(0x82aaff));
        assert_eq!(truecolor.slots, Color::from_u32(0xc099ff));
        assert_eq!(truecolor.service, Color::from_u32(0x4fd6be));
        assert_eq!(truecolor.focus, Color::from_u32(0x86e1fc));
        assert_eq!(truecolor.success, Color::from_u32(0x7bd88f));
        assert_eq!(truecolor.warning, Color::from_u32(0xf2cc60));
        assert_eq!(truecolor.error, Color::from_u32(0xff3b4e));

        let ansi = Palette::new(ColorMode::Ansi256);
        assert_eq!(ansi.text, Color::Indexed(189));
        assert_eq!(ansi.muted, Color::Indexed(103));
        assert_eq!(ansi.border, Color::Indexed(60));
        assert_eq!(ansi.registro, Color::Indexed(111));
        assert_eq!(ansi.slots, Color::Indexed(141));
        assert_eq!(ansi.service, Color::Indexed(79));
        assert_eq!(ansi.focus, Color::Indexed(81));
        assert_eq!(ansi.success, Color::Indexed(78));
        assert_eq!(ansi.warning, Color::Indexed(221));
        assert_eq!(ansi.error, Color::Indexed(196));

        let mono = Palette::new(ColorMode::Monochrome);
        for color in [
            mono.text,
            mono.muted,
            mono.border,
            mono.registro,
            mono.slots,
            mono.service,
            mono.focus,
            mono.success,
            mono.warning,
            mono.error,
        ] {
            assert_eq!(color, Color::Reset);
        }
    }
}
