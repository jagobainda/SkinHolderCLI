use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    Ansi256,
    Monochrome,
}

pub fn detect() -> ColorMode {
    ColorMode::Monochrome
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
        let _ = mode;
        Self {
            text: Color::Reset,
            muted: Color::Reset,
            border: Color::Reset,
            registro: Color::Reset,
            slots: Color::Reset,
            service: Color::Reset,
            focus: Color::Reset,
            success: Color::Reset,
            warning: Color::Reset,
            error: Color::Reset,
        }
    }
}
