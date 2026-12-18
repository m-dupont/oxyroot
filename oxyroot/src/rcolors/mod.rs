use num_derive::FromPrimitive;
use num_derive::ToPrimitive;

#[derive(Debug)]
pub enum Error {
    CantMakeColorNamedFromInteger(i16),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::CantMakeColorNamedFromInteger(i) => {
                write!(f, "can not make a ColorNamed from integer {}", i)
            }
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub enum Color {
    Named(ColorNamed),
    Int(i16),
}

impl Default for Color {
    fn default() -> Self {
        Self::Named(ColorNamed::default())
    }
}

impl Color {
    pub fn from_i16(i: i16) -> Self {
        match ColorNamed::from_i16(i) {
            Ok(ii) => Self::Named(ii),
            Err(_) => Self::Int(i),
        }
    }

    pub fn to_i16(&self) -> i16 {
        match self {
            // Every `ColorNamed` discriminant fits in `i16` (max 920), so the
            // cast is lossless and panic-free.
            Self::Named(o) => *o as i16,
            Self::Int(i) => *i,
        }
    }
}

#[derive(FromPrimitive, ToPrimitive, Default, Debug, Clone, Copy)]
pub enum ColorNamed {
    #[default]
    White = 0,
    Black = 1,
    Yellow = 400,
    Green = 416,
    Cyan = 432,
    Blue = 600,
    Magenta = 616,
    Red = 632,
    Orange = 800,
    Spring = 820,
    Teal = 840,
    Azure = 860,
    Violet = 880,
    Pink = 900,
    Gray = 920,
}

impl ColorNamed {
    pub fn from_i16(i: i16) -> Result<Self> {
        num::FromPrimitive::from_i16(i).ok_or(Error::CantMakeColorNamedFromInteger(i))
    }

    // pub fn to_i16(&self) -> Result<i16> {
    //     num::ToPrimitive::to_i16(self).ok_or_else(|| anyhow!("Cant make a i16 from {:?}", self))
    // }
}

#[cfg(test)]
mod tests {
    use super::Color;
    use super::ColorNamed;

    /// `Color::to_i16` must round-trip every `ColorNamed` discriminant
    /// (including the extremes 0 and 920) without panicking.
    #[test]
    fn to_i16_named_roundtrip() {
        let named = [
            ColorNamed::White,
            ColorNamed::Black,
            ColorNamed::Yellow,
            ColorNamed::Green,
            ColorNamed::Cyan,
            ColorNamed::Blue,
            ColorNamed::Magenta,
            ColorNamed::Red,
            ColorNamed::Orange,
            ColorNamed::Spring,
            ColorNamed::Teal,
            ColorNamed::Azure,
            ColorNamed::Violet,
            ColorNamed::Pink,
            ColorNamed::Gray,
        ];
        for c in named {
            let i = Color::Named(c).to_i16();
            assert_eq!(Color::from_i16(i).to_i16(), i);
            assert_eq!(Color::from_i16(i).to_i16(), c as i16);
        }
        assert_eq!(Color::Named(ColorNamed::White).to_i16(), 0);
        assert_eq!(Color::Named(ColorNamed::Gray).to_i16(), 920);
    }

    /// The `Int` arm still passes its value through.
    #[test]
    fn to_i16_int_passthrough() {
        assert_eq!(Color::Int(-5).to_i16(), -5);
        assert_eq!(Color::from_i16(999).to_i16(), 999);
    }
}
