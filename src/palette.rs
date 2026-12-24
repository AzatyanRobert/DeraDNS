use eframe::egui::Color32;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub tertiary: Color32,
    pub disabled: Color32,
    pub card: Color32,
    pub card_stroke: Color32,
    pub control_hover: Color32,
    pub close_hover: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_disabled: Color32,
    pub on_accent_disabled: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub toggle_off: Color32,
    pub toggle_off_hover: Color32,
    pub toggle_off_pressed: Color32,
    pub knob_off: Color32,
    pub knob_off_hover: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                bg: Color32::from_rgb(0x18, 0x12, 0x0E),
                text: Color32::from_rgb(0xF6, 0xEE, 0xE7),
                secondary: Color32::from_rgb(0xC8, 0xB5, 0xA5),
                tertiary: Color32::from_rgb(0x9B, 0x85, 0x74),
                disabled: Color32::from_rgb(0x6F, 0x5D, 0x50),
                card: Color32::from_rgb(0x25, 0x1C, 0x16),
                card_stroke: Color32::from_rgb(0x4D, 0x3A, 0x2D),
                control_hover: Color32::from_rgb(0x2D, 0x22, 0x1B),
                close_hover: Color32::from_rgb(0xC4, 0x2B, 0x1C),
                accent: Color32::from_rgb(0xF4, 0x7B, 0x20),
                accent_hover: Color32::from_rgb(0xFF, 0x92, 0x38),
                accent_pressed: Color32::from_rgb(0xE1, 0x6B, 0x14),
                accent_disabled: Color32::from_rgb(0x62, 0x43, 0x2B),
                on_accent_disabled: Color32::from_rgb(0xF7, 0xE7, 0xD8),
                success: Color32::from_rgb(0x10, 0x9F, 0x4B),
                warning: Color32::from_rgb(0xE0, 0x8A, 0x00),
                error: Color32::from_rgb(0xC4, 0x2B, 0x1C),
                toggle_off: Color32::from_rgb(0x46, 0x36, 0x2B),
                toggle_off_hover: Color32::from_rgb(0x52, 0x40, 0x33),
                toggle_off_pressed: Color32::from_rgb(0x5E, 0x49, 0x39),
                knob_off: Color32::from_rgb(0xD6, 0xC3, 0xB2),
                knob_off_hover: Color32::from_rgb(0xE4, 0xD2, 0xC2),
            }
        } else {
            Self {
                bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                text: Color32::from_rgb(0x2B, 0x1B, 0x10),
                secondary: Color32::from_rgb(0x71, 0x52, 0x3E),
                tertiary: Color32::from_rgb(0x9A, 0x7D, 0x68),
                disabled: Color32::from_rgb(0xC2, 0xAD, 0x9B),
                card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                card_stroke: Color32::from_rgb(0xE9, 0xC5, 0xA5),
                control_hover: Color32::from_rgb(0xF4, 0xE7, 0xDC),
                close_hover: Color32::from_rgb(0xC4, 0x2B, 0x1C),
                accent: Color32::from_rgb(0xF4, 0x7B, 0x20),
                accent_hover: Color32::from_rgb(0xFF, 0x92, 0x38),
                accent_pressed: Color32::from_rgb(0xE1, 0x6B, 0x14),
                accent_disabled: Color32::from_rgb(0xF8, 0xC9, 0x9F),
                on_accent_disabled: Color32::from_rgb(0x6A, 0x34, 0x0E),
                success: Color32::from_rgb(0x10, 0x9F, 0x4B),
                warning: Color32::from_rgb(0xE0, 0x8A, 0x00),
                error: Color32::from_rgb(0xC4, 0x2B, 0x1C),
                toggle_off: Color32::from_rgb(0xE9, 0xD9, 0xCC),
                toggle_off_hover: Color32::from_rgb(0xE2, 0xC9, 0xB3),
                toggle_off_pressed: Color32::from_rgb(0xDA, 0xB9, 0x9D),
                knob_off: Color32::from_rgb(0x79, 0x61, 0x51),
                knob_off_hover: Color32::from_rgb(0x6A, 0x53, 0x45),
            }
        }
    }
}
