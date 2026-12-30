//! Persistent hairstyle asset document and mounted project state.
//!
//! The asset owns its rooted guide curves and their scalp bindings. The same
//! document can be saved on its own, replaced as one atomic asset, and kept on
//! the project while mount/unmount only changes whether it contributes strands.

use std::collections::BTreeSet;

use media_types::Error;
use serde::{Deserialize, Serialize};

fn default_width_axis() -> [f32; 3] {
    [1.0, 0.0, 0.0]
}

fn default_widths() -> [f32; 2] {
    [4.0, 1.0]
}

fn default_splits() -> u32 {
    1
}


/// One persistent hair root and cubic guide in its scalp triangle frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HairStrandRoot {
    /// Strand name, unique within one asset.
    pub name: String,
    /// Current bound scalp face index; rebound by triangle corner ids.
    #[serde(default)]
    pub face: u32,
    /// Expected scalp triangle corner vertex ids.
    pub triangle: [u32; 3],
    /// Barycentric weights matching `triangle` corner order.
    pub barycentric: [f32; 3],
    /// Three cubic Bezier handles relative to the root in the scalp frame.
    pub guide: [[f32; 3]; 3],
    /// Longitudinal sampling steps, 2..=512.
    pub steps: u32,
    /// Optional locked strand length in millimetres.
    #[serde(default)]
    pub lock_length_mm: Option<f32>,
    /// Layer offset along the scalp normal in millimetres.
    #[serde(default)]
    pub layer_offset_mm: f32,
    /// Width direction in the scalp frame.
    #[serde(default = "default_width_axis")]
    pub width_axis: [f32; 3],
    /// Full ribbon width at root and tip in millimetres.
    #[serde(default = "default_widths")]
    pub widths: [f32; 2],
    /// Total right-handed twist in degrees.
    #[serde(default)]
    pub twist_degrees: f32,
    /// Number of split children, 1..=8.
    #[serde(default = "default_splits")]
    pub splits: u32,
    /// Lateral spacing of split children at the tip in millimetres.
    #[serde(default)]
    pub split_spread_mm: f32,
    /// Semantic hair region such as fringe, temple, crown, back or nape.
    #[serde(default)]
    pub region: String,
    /// Overlap draw order; lower values draw first.
    #[serde(default)]
    pub overlap_order: i32,
}

impl HairStrandRoot {
    /// Validates one root before it enters an asset document.
    ///
    /// # Errors
    /// Returns `invalid_input` naming the malformed field.
    pub fn validate(&self) -> Result<(), Error> {
        if self.name.trim().is_empty() {
            return Err(Error::invalid_input("hairstyle: strand name is empty"));
        }
        if !(2..=512).contains(&self.steps) {
            return Err(Error::invalid_input(format!(
                "hairstyle: strand `{}` expected 2..=512 steps",
                self.name
            )));
        }
        if let Some(lock) = self.lock_length_mm {
            if !lock.is_finite() || lock <= 0.0 {
                return Err(Error::invalid_input(format!(
                    "hairstyle: strand `{}` lock length must be positive and finite",
                    self.name
                )));
            }
        }
        if !self.layer_offset_mm.is_finite()
            || !self.twist_degrees.is_finite()
            || !self.split_spread_mm.is_finite()
            || !(1..=8).contains(&self.splits)
            || !self.widths.iter().all(|value| value.is_finite() && *value > 0.0)
            || self.width_axis.iter().any(|value| !value.is_finite())
        {
            return Err(Error::invalid_input(format!(
                "hairstyle: strand `{}` needs finite layer/twist/spread, positive widths, 1..=8 splits and a finite width axis",
                self.name
            )));
        }
        if self.guide.iter().flatten().any(|value| !value.is_finite())
            || self.barycentric.iter().any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(Error::invalid_input(format!(
                "hairstyle: strand `{}` guide or barycentric is invalid",
                self.name
            )));
        }
        let bary_sum: f32 = self.barycentric.iter().sum();
        if (bary_sum - 1.0).abs() > 1e-4 {
            return Err(Error::invalid_input(format!(
                "hairstyle: strand `{}` barycentric must sum to one",
                self.name
            )));
        }
        Ok(())
    }
}

/// One independent, saveable hairstyle asset document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HairstyleAsset {
    /// Asset display name.
    pub name: String,
    /// Schema version; currently one.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Rooted guide curves and their persistent scalp bindings.
    #[serde(default)]
    pub guide_curves: Vec<HairStrandRoot>,
}

fn default_schema_version() -> u32 {
    1
}

impl HairstyleAsset {
    /// Validates the asset name, schema version and every guide curve.
    ///
    /// # Errors
    /// Returns `invalid_input` naming the duplicate or malformed entry.
    pub fn validate(&self) -> Result<(), Error> {
        if self.name.trim().is_empty() {
            return Err(Error::invalid_input("hairstyle: asset name is empty"));
        }
        if self.schema_version != 1 {
            return Err(Error::invalid_input(format!(
                "hairstyle `{}`: unsupported schema version {}",
                self.name, self.schema_version
            )));
        }
        let mut names = BTreeSet::new();
        for root in &self.guide_curves {
            if !names.insert(root.name.as_str()) {
                return Err(Error::invalid_input(format!(
                    "hairstyle `{}`: strand `{}` is declared more than once",
                    self.name, root.name
                )));
            }
            root.validate()?;
        }
        Ok(())
    }
}

/// Project-saved hairstyle asset and its mounted flag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHairstyle {
    /// Independent hairstyle asset document.
    pub asset: HairstyleAsset,
    /// Whether the mounted asset contributes strands to the scene.
    #[serde(default)]
    pub mounted: bool,
}

impl ProjectHairstyle {
    /// Validates the embedded asset document.
    ///
    /// # Errors
    /// Returns `invalid_input` when the asset is malformed.
    pub fn validate(&self) -> Result<(), Error> {
        self.asset.validate()
    }
}