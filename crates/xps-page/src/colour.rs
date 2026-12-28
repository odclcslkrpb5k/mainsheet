//! Colours (ECMA-388 §15): to what a screen shows, sRGB in bytes, and an opacity.

use mainsheet_raster::Rgb;
use mainsheet_xps_syntax::values::Color;

/// A colour, and how opaque it is, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tint {
    pub(crate) colour: Rgb,
    pub(crate) opacity: f64,
}

/// The value of a byte that shows all of a channel.
const FULL: f64 = 255.0;

/// A channel, 0 to 1, as a byte.
pub(crate) fn byte(value: f64) -> u8 {
    let scaled = (value.clamp(0.0, 1.0) * FULL).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 255, as just seen to; a number that is none becomes 0"
    )]
    let byte = scaled as u8;
    byte
}

/// A channel of linear light as sRGB has it (IEC 61966-2-1), both 0 to 1.
pub(crate) fn from_linear(value: f64) -> f64 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

/// The tint a colour stands for, and whether it is by a profile, which is not looked at: a colour of 3 channels is then
/// taken for RGB, and one of more by its first four for CMYK, as the standard has it for a profile that cannot be used
/// (§15.1.4).
pub(crate) fn tint(written: &Color<'_>) -> (Tint, bool) {
    match *written {
        Color::Srgb([opacity, red, green, blue]) => {
            let opacity = f64::from(opacity) / FULL;
            (Tint { colour: Rgb([red, green, blue]), opacity }, false)
        }
        Color::ScRgb([opacity, red, green, blue]) => {
            let colour = Rgb([red, green, blue].map(|channel| byte(from_linear(channel))));
            (Tint { colour, opacity: opacity.clamp(0.0, 1.0) }, false)
        }
        Color::Profile { opacity, channels: [a, b, c, d, ..], count, .. } => {
            let channels = if count <= 3 {
                [a, b, c]
            } else {
                let black = d.clamp(0.0, 1.0);
                [a, b, c].map(|ink| (1.0 - ink.clamp(0.0, 1.0)) * (1.0 - black))
            };
            let colour = Rgb(channels.map(byte));
            (Tint { colour, opacity: opacity.clamp(0.0, 1.0) }, true)
        }
    }
}
