// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Balanced,
    FewestSupports,
    Fastest,
    BestQuality,
    #[serde(rename = "most_per_plate", alias = "smallest_footprint")]
    SmallestFootprint,
}
impl Preset {
    pub fn weights(self) -> [f64; 4] {
        match self {
            Self::Balanced => [1., 1., 1., 0.02],
            Self::FewestSupports => [2.5, 0.6, 0.5, 0.01],
            Self::Fastest => [0.2, 4., 0.3, 0.01],
            Self::BestQuality => [0.7, 0.7, 4., 0.01],
            Self::SmallestFootprint => [0.25, 0.4, 0.3, 20.],
        }
    }
}
/// What Auto prepare optimises a part for, orientation and supports alike.
///
/// - `Functional`: the fastest print, and supports only as strict as the
///   part needs to print (every island held; short ledges and small
///   overhangs left to print on their own; a smaller safety margin).
/// - `Artistic`: the best surface and detail: stair stepping at the
///   printer's real layer height and pixel size, support marks where they
///   show least, and fully supported with many light tips, the way resin
///   slicers support display models, however long it prints.
/// - `Hybrid`: a mix of the two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepareMode {
    #[default]
    Functional,
    Hybrid,
    Artistic,
}
impl PrepareMode {
    /// How much surface quality counts, 0 (Functional) to 1 (Artistic).
    pub fn quality(self) -> f64 {
        match self {
            Self::Functional => 0.0,
            Self::Hybrid => 0.5,
            Self::Artistic => 1.0,
        }
    }
    /// Parses `functional`, `hybrid` or `artistic` (any case).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "functional" => Some(Self::Functional),
            "hybrid" => Some(Self::Hybrid),
            "artistic" => Some(Self::Artistic),
            _ => None,
        }
    }
}
pub const ZERO_SUPPORT_HEAD_START_COPIES: usize = 10;
pub const FILL_PLATE_WEIGHTS: [f64; 4] = [2., 0.6, 1., 6.];
