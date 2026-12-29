//! Open3D styling extension: shader classes, texture samplers, outlines and authored normals.
//!
//! The neutral mesh document owns geometry, material slots and embedded PNG
//! bytes. This module owns the product-level styling that the Open3D renderer
//! honours: per-material cel-shading classes and parameters, extra texture
//! usages (mask, emission, separate roughness and metallic) with explicit
//! sampler settings, controllable outlines and custom vertex or corner normals.
//!
//! Styling is persisted as one additive top-level `styling` member beside the
//! neutral document fields, so documents without styling keep their canonical
//! bytes and every existing reader of the neutral fields is unaffected.

use std::collections::BTreeMap;

use media_types::Error;
use serde_json::{Map, Value, json};

/// Canonical texture usage names understood by styling bindings.
pub const TEXTURE_USAGES: [&str; 11] = [
    "base", "normal", "metallic-roughness", "mask", "emission", "roughness", "metallic", "face-protect", "hair-flow", "hair-mask", "bang-mask",
];

/// How a material shades in the stylised toon pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadingClass {
    /// The historical neutral cel ramp (three cool bands with a small rim).
    Classic,
    /// Soft warm skin shading with gentle rim and light transmission.
    Skin,
    /// High-contrast strands with a tight highlight and stronger rim.
    Hair,
    /// Muted cloth shading with low specular and a hint of backlight.
    Cloth,
    /// Hard metallic ramp with a broad coloured highlight and strong rim.
    Metal,
    /// Crisp, glossy eye shading with a very tight highlight.
    Eye,
}

impl ShadingClass {
    /// Canonical spelling used by commands, JSON and the host API.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Skin => "skin",
            Self::Hair => "hair",
            Self::Cloth => "cloth",
            Self::Metal => "metal",
            Self::Eye => "eye",
        }
    }

    /// Parses a canonical shading class spelling.
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "classic" => Self::Classic,
            "skin" => Self::Skin,
            "hair" => Self::Hair,
            "cloth" => Self::Cloth,
            "metal" => Self::Metal,
            "eye" => Self::Eye,
            other => {
                return Err(Error::invalid_input(format!(
                    "styling: unknown shading class `{other}`, expected one of classic, skin, hair, cloth, metal, eye"
                )));
            }
        })
    }
}

/// One material slot's cel-shading parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialStyle {
    /// Shading class whose defaults seeded this style.
    pub class: ShadingClass,
    /// Ascending facing thresholds in `0..=1`; `bands.len() + 1` bands exist.
    pub bands: Vec<f32>,
    /// Brightness gain per band, from the shadow side to the lit side.
    pub band_gains: Vec<f32>,
    /// Multiplicative tint applied to every band except the brightest one.
    pub shadow_tint: [f32; 3],
    /// Additive rim colour.
    pub rim_color: [f32; 3],
    /// Rim strength, zero turns the rim off.
    pub rim_strength: f32,
    /// Rim falloff exponent.
    pub rim_power: f32,
    /// Additive specular colour.
    pub specular_color: [f32; 3],
    /// Specular strength, zero turns the highlight off.
    pub specular_strength: f32,
    /// Specular exponent, at least one.
    pub specular_power: f32,
    /// Additive emission colour; black adds nothing.
    pub emission: [f32; 3],
    /// Emission multiplier; also scales an emission map.
    pub emission_strength: f32,
    /// Transmitted backlight strength.
    pub backlight: f32,
    /// Additive backlight colour.
    pub backlight_color: [f32; 3],
    /// Alpha below this cutoff is discarded; zero keeps every pixel.
    pub transparency_cutoff: f32,
    /// Value multiplier floor for a mask texture: `floor..1` maps mask `0..1`.
    pub mask_floor: f32,
    /// Whether back faces stay visible with a flipped normal.
    pub double_sided: bool,

    /// face-shadow strength on this skin-like slot, `0..1`; zero turns it off.
    pub face_shadow: f32,
    /// face-shadow softening width in the `0..1` facing band.
    pub face_softness: f32,
    /// nose/mouth/eye周 protection weight, `0..1`.
    pub face_protect: f32,
    /// bang projection strength cast onto the face, `0..1`.
    pub bang_strength: f32,
    /// hair anisotropic strand highlight strength, `0..1`.
    pub hair_aniso: f32,
    /// secondary strand highlight band strength, `0..1`.
    pub hair_secondary: f32,
    /// strand flow offset along the hair direction, `-1..1`.
    pub hair_offset: f32,
    /// root suppression along the strand, `0..1`.
    pub hair_root: f32,
    /// tip enhancement along the strand, `0..1`.
    pub hair_tip: f32,
    /// backlight hair transmission, `0..1`.
    pub hair_transmission: f32,
    /// eye secondary highlight toggle; when false the second eye glint is suppressed.
    pub eye_secondary: bool,
    /// Evaluate specular with the shared GGX/Smith/Fresnel microfacet
    /// model, consuming the roughness map. False keeps the legacy Toon/Material
    /// highlight byte-for-byte so earlier documents render unchanged.
    pub physical_specular: bool,
    /// Roughness of the narrow (second) reflection peak, `0.04..=1`.
    pub narrow_roughness: f32,
    /// Share of the specular budget given to the narrow peak, `0..=1`.
    /// Zero keeps a single broad peak; a bound mask map weighs it per region.
    pub narrow_weight: f32,
    /// Runtime wetness overlay in `0..=1`; drives roughness down without
    /// changing the authored material definition.
    pub wetness: f32,
    /// Optional shared surface name referenced by this slot.
    pub surface: Option<String>,
}

impl Default for MaterialStyle {
    fn default() -> Self {
        Self::of(ShadingClass::Classic)
    }
}

impl MaterialStyle {
    /// Builds the default parameters of one shading class.
    #[must_use]
    pub fn of(class: ShadingClass) -> Self {
        let mut style = Self {
            class,
            bands: vec![0.24, 0.6],
            band_gains: vec![0.66, 0.84, 1.0],
            shadow_tint: [1.0, 1.0, 1.0],
            rim_color: [1.0, 1.0, 1.0],
            rim_strength: 0.18,
            rim_power: 3.0,
            specular_color: [1.0, 1.0, 1.0],
            specular_strength: 0.0,
            specular_power: 16.0,
            emission: [0.0, 0.0, 0.0],
            emission_strength: 1.0,
            backlight: 0.0,
            backlight_color: [1.0, 1.0, 1.0],
            transparency_cutoff: 0.0,
            mask_floor: 0.25,
            double_sided: false,
            face_shadow: 0.0,
            face_softness: 0.25,
            face_protect: 0.0,
            bang_strength: 0.0,
            hair_aniso: 0.0,
            hair_secondary: 0.0,
            hair_offset: 0.0,
            hair_root: 0.0,
            hair_tip: 0.0,
            hair_transmission: 0.0,
            eye_secondary: false,
            physical_specular: false,
            narrow_roughness: 0.25,
            narrow_weight: 0.0,
            wetness: 0.0,
            surface: None,
        };
        match class {
            ShadingClass::Classic => {}
            ShadingClass::Skin => {
                style.bands = vec![0.16, 0.52];
                style.band_gains = vec![0.74, 0.9, 1.0];
                style.shadow_tint = [1.0, 0.86, 0.82];
                style.rim_color = [1.0, 0.94, 0.9];
                style.rim_strength = 0.12;
                style.rim_power = 2.5;
                style.specular_color = [1.0, 0.95, 0.9];
                style.specular_strength = 0.08;
                style.specular_power = 24.0;
                style.backlight = 0.08;
                style.backlight_color = [1.0, 0.55, 0.45];
            }
            ShadingClass::Hair => {
                style.bands = vec![0.2, 0.58];
                style.band_gains = vec![0.58, 0.82, 1.0];
                style.shadow_tint = [0.84, 0.88, 1.0];
                style.rim_color = [0.85, 0.92, 1.0];
                style.rim_strength = 0.28;
                style.rim_power = 2.0;
                style.specular_strength = 0.5;
                style.specular_power = 48.0;
                style.backlight = 0.16;
                style.backlight_color = [0.9, 0.8, 1.0];
            }
            ShadingClass::Cloth => {
                style.bands = vec![0.24, 0.6];
                style.band_gains = vec![0.7, 0.86, 1.0];
                style.shadow_tint = [0.9, 0.9, 1.0];
                style.rim_strength = 0.1;
                style.rim_power = 2.0;
                style.specular_strength = 0.05;
                style.specular_power = 12.0;
                style.backlight = 0.05;
            }
            ShadingClass::Metal => {
                style.bands = vec![0.3, 0.7];
                style.band_gains = vec![0.38, 0.62, 1.0];
                style.shadow_tint = [0.8, 0.86, 0.96];
                style.rim_strength = 0.42;
                style.rim_power = 4.0;
                style.specular_strength = 1.1;
                style.specular_power = 64.0;
                style.backlight = 0.0;
            }
            ShadingClass::Eye => {
                style.bands = vec![0.1, 0.45];
                style.band_gains = vec![0.55, 0.8, 1.0];
                style.shadow_tint = [0.85, 0.9, 1.0];
                style.rim_strength = 0.05;
                style.rim_power = 3.0;
                style.specular_strength = 1.4;
                style.specular_power = 96.0;
                style.backlight = 0.0;
            }
        }
        style
    }

    /// Evaluates the ramp gain at one facing value.
    #[must_use]
    pub fn ramp_gain(&self, facing: f32) -> (usize, f32) {
        for (index, threshold) in self.bands.iter().enumerate() {
            if facing <= *threshold {
                return (index, self.band_gains.get(index).copied().unwrap_or(1.0));
            }
        }
        (self.bands.len(), self.band_gains.last().copied().unwrap_or(1.0))
    }

    /// Rejects a style that cannot shade deterministically.
    pub fn validate(&self) -> Result<(), Error> {
        if self.bands.len() != self.band_gains.len().saturating_sub(1) {
            return Err(Error::invalid_input(format!(
                "styling: {} bands need {} gains, got {}",
                self.bands.len(),
                self.bands.len() + 1,
                self.band_gains.len()
            )));
        }
        if self.band_gains.is_empty() {
            return Err(Error::invalid_input("styling: a ramp needs at least one band gain"));
        }
        let mut previous = 0.0f32;
        for threshold in &self.bands {
            if !threshold.is_finite() || !(0.0..=1.0).contains(threshold) || *threshold <= previous {
                return Err(Error::invalid_input(format!(
                    "styling: band thresholds must be finite and strictly ascending inside 0..=1, got {threshold}"
                )));
            }
            previous = *threshold;
        }
        if self.band_gains.iter().any(|gain| !gain.is_finite() || *gain < 0.0) {
            return Err(Error::invalid_input("styling: band gains must be finite and non-negative"));
        }
        let non_negative = |values: &[f32; 3], name: &str| -> Result<(), Error> {
            if values.iter().all(|value| value.is_finite() && *value >= 0.0) {
                Ok(())
            }
            else {
                Err(Error::invalid_input(format!("styling: {name} must be finite and non-negative")))
            }
        };
        non_negative(&self.shadow_tint, "shadowTint")?;
        non_negative(&self.rim_color, "rimColor")?;
        non_negative(&self.specular_color, "specularColor")?;
        non_negative(&self.emission, "emission")?;
        non_negative(&self.backlight_color, "backlightColor")?;
        let scalar = |value: f32, name: &str, low: f32, high: f32| -> Result<(), Error> {
            if value.is_finite() && value >= low && (high.is_infinite() || value <= high) {
                Ok(())
            }
            else {
                Err(Error::invalid_input(format!("styling: {name} must be inside {low}..={high}, got {value}")))
            }
        };
        scalar(self.rim_strength, "rimStrength", 0.0, f32::INFINITY)?;
        scalar(self.rim_power, "rimPower", 0.0, f32::INFINITY)?;
        scalar(self.specular_strength, "specularStrength", 0.0, f32::INFINITY)?;
        scalar(self.specular_power, "specularPower", 1.0, 2048.0)?;
        scalar(self.emission_strength, "emissionStrength", 0.0, f32::INFINITY)?;
        scalar(self.backlight, "backlight", 0.0, f32::INFINITY)?;
        scalar(self.transparency_cutoff, "transparencyCutoff", 0.0, 1.0)?;
        scalar(self.mask_floor, "maskFloor", 0.0, 1.0)?;
        scalar(self.face_shadow, "faceShadow", 0.0, 1.0)?;
        scalar(self.face_softness, "faceSoftness", 0.0, 1.0)?;
        scalar(self.face_protect, "faceProtect", 0.0, 1.0)?;
        scalar(self.bang_strength, "bangStrength", 0.0, 1.0)?;
        scalar(self.hair_aniso, "hairAniso", 0.0, 1.0)?;
        scalar(self.hair_secondary, "hairSecondary", 0.0, 1.0)?;
        scalar(self.hair_offset, "hairOffset", -1.0, 1.0)?;
        scalar(self.hair_root, "hairRoot", 0.0, 1.0)?;
        scalar(self.hair_tip, "hairTip", 0.0, 1.0)?;
        scalar(self.hair_transmission, "hairTransmission", 0.0, 1.0)?;
        scalar(self.narrow_roughness, "narrowRoughness", 0.04, 1.0)?;
        scalar(self.narrow_weight, "narrowWeight", 0.0, 1.0)?;
        scalar(self.wetness, "wetness", 0.0, 1.0)?;
        Ok(())
    }
}

/// Partial material style update; absent members keep the current value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialStylePatch {
    /// Replacement shading class; present resets other absent members to the class defaults.
    pub class: Option<ShadingClass>,
    /// Replacement ramp thresholds.
    pub bands: Option<Vec<f32>>,
    /// Replacement ramp gains.
    pub band_gains: Option<Vec<f32>>,
    /// Replacement shadow tint.
    pub shadow_tint: Option<[f32; 3]>,
    /// Replacement rim colour.
    pub rim_color: Option<[f32; 3]>,
    /// Replacement rim strength.
    pub rim_strength: Option<f32>,
    /// Replacement rim exponent.
    pub rim_power: Option<f32>,
    /// Replacement specular colour.
    pub specular_color: Option<[f32; 3]>,
    /// Replacement specular strength.
    pub specular_strength: Option<f32>,
    /// Replacement specular exponent.
    pub specular_power: Option<f32>,
    /// Replacement emission colour.
    pub emission: Option<[f32; 3]>,
    /// Replacement emission multiplier.
    pub emission_strength: Option<f32>,
    /// Replacement backlight strength.
    pub backlight: Option<f32>,
    /// Replacement backlight colour.
    pub backlight_color: Option<[f32; 3]>,
    /// Replacement alpha cutoff.
    pub transparency_cutoff: Option<f32>,
    /// Replacement mask value floor.
    pub mask_floor: Option<f32>,
    /// Replacement double-sided flag.
    pub double_sided: Option<bool>,
    /// face-shadow strength.
    pub face_shadow: Option<f32>,
    /// face-shadow softening width.
    pub face_softness: Option<f32>,
    /// nose/mouth/eye周 protection weight.
    pub face_protect: Option<f32>,
    /// bang projection strength.
    pub bang_strength: Option<f32>,
    /// hair anisotropic strand highlight strength.
    pub hair_aniso: Option<f32>,
    /// secondary strand highlight band strength.
    pub hair_secondary: Option<f32>,
    /// strand flow offset.
    pub hair_offset: Option<f32>,
    /// root suppression.
    pub hair_root: Option<f32>,
    /// tip enhancement.
    pub hair_tip: Option<f32>,
    /// backlight hair transmission.
    pub hair_transmission: Option<f32>,
    /// eye secondary highlight toggle.
    pub eye_secondary: Option<bool>,
    /// Switch the specular path to the shared GGX microfacet model.
    pub physical_specular: Option<bool>,
    /// Narrow peak roughness.
    pub narrow_roughness: Option<f32>,
    /// Narrow peak budget share.
    pub narrow_weight: Option<f32>,
    /// Runtime wetness overlay.
    pub wetness: Option<f32>,
    /// Optional shared surface name to reference.
    pub surface: Option<String>,
}

impl MaterialStylePatch {
    /// Applies this patch over an existing style and validates the result.
    pub fn apply(&self, existing: Option<&MaterialStyle>) -> Result<MaterialStyle, Error> {
        let mut style = match (self.class, existing) {
            (Some(class), _) => MaterialStyle::of(class),
            (None, Some(current)) => current.clone(),
            (None, None) => MaterialStyle::of(ShadingClass::Classic),
        };
        if let Some(bands) = &self.bands {
            if self.band_gains.is_none() && style.band_gains.len() != bands.len() + 1 {
                // Resample the previous ramp so changing only the thresholds
                // keeps a monotone set of gains.
                let old_bands = style.bands.clone();
                let old_gains = style.band_gains.clone();
                let mut gains = Vec::with_capacity(bands.len() + 1);
                let mut lower = 0.0f32;
                for threshold in bands {
                    let mid = (lower + threshold) * 0.5;
                    gains.push(evaluate_ramp(&old_bands, &old_gains, mid));
                    lower = *threshold;
                }
                gains.push(evaluate_ramp(&old_bands, &old_gains, (lower + 1.0) * 0.5));
                style.band_gains = gains;
            }
            style.bands = bands.clone();
        }
        if let Some(gains) = &self.band_gains {
            style.band_gains = gains.clone();
        }
        if let Some(value) = self.shadow_tint {
            style.shadow_tint = value;
        }
        if let Some(value) = self.rim_color {
            style.rim_color = value;
        }
        if let Some(value) = self.rim_strength {
            style.rim_strength = value;
        }
        if let Some(value) = self.rim_power {
            style.rim_power = value;
        }
        if let Some(value) = self.specular_color {
            style.specular_color = value;
        }
        if let Some(value) = self.specular_strength {
            style.specular_strength = value;
        }
        if let Some(value) = self.specular_power {
            style.specular_power = value;
        }
        if let Some(value) = self.emission {
            style.emission = value;
        }
        if let Some(value) = self.emission_strength {
            style.emission_strength = value;
        }
        if let Some(value) = self.backlight {
            style.backlight = value;
        }
        if let Some(value) = self.backlight_color {
            style.backlight_color = value;
        }
        if let Some(value) = self.transparency_cutoff {
            style.transparency_cutoff = value;
        }
        if let Some(value) = self.mask_floor {
            style.mask_floor = value;
        }
        if let Some(value) = self.double_sided {
            style.double_sided = value;
        }
        if let Some(value) = self.face_shadow {
            style.face_shadow = value;
        }
        if let Some(value) = self.face_softness {
            style.face_softness = value;
        }
        if let Some(value) = self.face_protect {
            style.face_protect = value;
        }
        if let Some(value) = self.bang_strength {
            style.bang_strength = value;
        }
        if let Some(value) = self.hair_aniso {
            style.hair_aniso = value;
        }
        if let Some(value) = self.hair_secondary {
            style.hair_secondary = value;
        }
        if let Some(value) = self.hair_offset {
            style.hair_offset = value;
        }
        if let Some(value) = self.hair_root {
            style.hair_root = value;
        }
        if let Some(value) = self.hair_tip {
            style.hair_tip = value;
        }
        if let Some(value) = self.hair_transmission {
            style.hair_transmission = value;
        }
        if let Some(value) = self.eye_secondary {
            style.eye_secondary = value;
        }
        if let Some(value) = self.physical_specular {
            style.physical_specular = value;
        }
        if let Some(value) = self.narrow_roughness {
            style.narrow_roughness = value;
        }
        if let Some(value) = self.narrow_weight {
            style.narrow_weight = value;
        }
        if let Some(value) = self.wetness {
            style.wetness = value;
        }
        if let Some(value) = &self.surface {
            style.surface = Some(value.clone());
        }
        style.validate()?;
        Ok(style)
    }

    /// Whether this patch sets no field at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.class.is_none()
            && self.bands.is_none()
            && self.band_gains.is_none()
            && self.shadow_tint.is_none()
            && self.rim_color.is_none()
            && self.rim_strength.is_none()
            && self.rim_power.is_none()
            && self.specular_color.is_none()
            && self.specular_strength.is_none()
            && self.specular_power.is_none()
            && self.emission.is_none()
            && self.emission_strength.is_none()
            && self.backlight.is_none()
            && self.backlight_color.is_none()
            && self.transparency_cutoff.is_none()
            && self.mask_floor.is_none()
            && self.double_sided.is_none()
            && self.face_shadow.is_none()
            && self.face_softness.is_none()
            && self.face_protect.is_none()
            && self.bang_strength.is_none()
            && self.hair_aniso.is_none()
            && self.hair_secondary.is_none()
            && self.hair_offset.is_none()
            && self.hair_root.is_none()
            && self.hair_tip.is_none()
            && self.hair_transmission.is_none()
            && self.eye_secondary.is_none()
            && self.physical_specular.is_none()
            && self.narrow_roughness.is_none()
            && self.narrow_weight.is_none()
            && self.wetness.is_none()
            && self.surface.is_none()
    }

    /// Folds `newer` over this patch field by field; every field `newer` sets
    /// replaces the matching field and absent fields keep what was already set.
    pub fn overlay_newer(&mut self, newer: &Self) {
        macro_rules! take {
            ($($field:ident),* $(,)?) => {
                $(if let Some(value) = newer.$field.clone() { self.$field = Some(value); })*
            };
        }
        take!(
            class,
            bands,
            band_gains,
            shadow_tint,
            rim_color,
            rim_strength,
            rim_power,
            specular_color,
            specular_strength,
            specular_power,
            emission,
            emission_strength,
            backlight,
            backlight_color,
            transparency_cutoff,
            mask_floor,
            double_sided,
            face_shadow,
            face_softness,
            face_protect,
            bang_strength,
            hair_aniso,
            hair_secondary,
            hair_offset,
            hair_root,
            hair_tip,
            hair_transmission,
            eye_secondary,
            physical_specular,
            narrow_roughness,
            narrow_weight,
            wetness,
            surface,
        );
    }

    /// The sparse patch that reproduces `full` when applied over `base`.
    ///
    /// Used to migrate legacy documents that froze every field of an object
    /// override: only the fields that actually differ from the slot's base
    /// response become overrides, so later base edits flow through again.
    #[must_use]
    pub fn diff_from(full: &MaterialStyle, base: &MaterialStyle) -> Self {
        let mut patch = Self::default();
        if full.class != base.class {
            patch.class = Some(full.class);
        }
        if full.bands != base.bands {
            patch.bands = Some(full.bands.clone());
        }
        if full.band_gains != base.band_gains {
            patch.band_gains = Some(full.band_gains.clone());
        }
        if full.shadow_tint != base.shadow_tint {
            patch.shadow_tint = Some(full.shadow_tint);
        }
        if full.rim_color != base.rim_color {
            patch.rim_color = Some(full.rim_color);
        }
        if full.rim_strength != base.rim_strength {
            patch.rim_strength = Some(full.rim_strength);
        }
        if full.rim_power != base.rim_power {
            patch.rim_power = Some(full.rim_power);
        }
        if full.specular_color != base.specular_color {
            patch.specular_color = Some(full.specular_color);
        }
        if full.specular_strength != base.specular_strength {
            patch.specular_strength = Some(full.specular_strength);
        }
        if full.specular_power != base.specular_power {
            patch.specular_power = Some(full.specular_power);
        }
        if full.emission != base.emission {
            patch.emission = Some(full.emission);
        }
        if full.emission_strength != base.emission_strength {
            patch.emission_strength = Some(full.emission_strength);
        }
        if full.backlight != base.backlight {
            patch.backlight = Some(full.backlight);
        }
        if full.backlight_color != base.backlight_color {
            patch.backlight_color = Some(full.backlight_color);
        }
        if full.transparency_cutoff != base.transparency_cutoff {
            patch.transparency_cutoff = Some(full.transparency_cutoff);
        }
        if full.mask_floor != base.mask_floor {
            patch.mask_floor = Some(full.mask_floor);
        }
        if full.double_sided != base.double_sided {
            patch.double_sided = Some(full.double_sided);
        }
        if full.face_shadow != base.face_shadow {
            patch.face_shadow = Some(full.face_shadow);
        }
        if full.face_softness != base.face_softness {
            patch.face_softness = Some(full.face_softness);
        }
        if full.face_protect != base.face_protect {
            patch.face_protect = Some(full.face_protect);
        }
        if full.bang_strength != base.bang_strength {
            patch.bang_strength = Some(full.bang_strength);
        }
        if full.hair_aniso != base.hair_aniso {
            patch.hair_aniso = Some(full.hair_aniso);
        }
        if full.hair_secondary != base.hair_secondary {
            patch.hair_secondary = Some(full.hair_secondary);
        }
        if full.hair_offset != base.hair_offset {
            patch.hair_offset = Some(full.hair_offset);
        }
        if full.hair_root != base.hair_root {
            patch.hair_root = Some(full.hair_root);
        }
        if full.hair_tip != base.hair_tip {
            patch.hair_tip = Some(full.hair_tip);
        }
        if full.hair_transmission != base.hair_transmission {
            patch.hair_transmission = Some(full.hair_transmission);
        }
        if full.eye_secondary != base.eye_secondary {
            patch.eye_secondary = Some(full.eye_secondary);
        }
        if full.physical_specular != base.physical_specular {
            patch.physical_specular = Some(full.physical_specular);
        }
        if full.narrow_roughness != base.narrow_roughness {
            patch.narrow_roughness = Some(full.narrow_roughness);
        }
        if full.narrow_weight != base.narrow_weight {
            patch.narrow_weight = Some(full.narrow_weight);
        }
        if full.wetness != base.wetness {
            patch.wetness = Some(full.wetness);
        }
        if full.surface != base.surface {
            patch.surface = full.surface.clone();
        }
        patch
    }
}

/// One object/slot material override: only the fields the author set.
///
/// The stored patch is layered field by field over the slot's base material
/// and shared surface at evaluation time, so a later edit to the shared slot
/// still reaches this object for every field the override never set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectStyleOverride {
    /// Field-level overrides; absent fields inherit from the slot base.
    pub patch: MaterialStylePatch,
}

fn evaluate_ramp(bands: &[f32], gains: &[f32], facing: f32) -> f32 {
    for (index, threshold) in bands.iter().enumerate() {
        if facing <= *threshold {
            return gains.get(index).copied().unwrap_or(1.0);
        }
    }
    gains.last().copied().unwrap_or(1.0)
}

/// Texture usage a styling binding names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextureUsageStyle {
    /// Base colour map; mirrors the neutral slot's base texture.
    Base,
    /// Tangent-space normal map; mirrors the neutral normal texture.
    Normal,
    /// Packed metallic-roughness map; mirrors the neutral slot texture.
    MetallicRoughness,
    /// Local value control mask.
    Mask,
    /// Additive emission map.
    Emission,
    /// Scalar roughness map.
    Roughness,
    /// Scalar metallic map.
    Metallic,
    /// Face-region protection mask: protects nose, mouth and eye周 from the face shadow.
    FaceProtect,
    /// Hair strand flow direction field: RG encodes the tangent-plane strand direction.
    HairFlow,
    /// Hair root/tip mask: G scales root to tip along the strand.
    HairMask,
    /// Bang projection mask: strengths the bang shadow cast onto the face.
    BangMask,
}

impl TextureUsageStyle {
    /// Canonical spelling used by commands, JSON and the host API.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Normal => "normal",
            Self::MetallicRoughness => "metallic-roughness",
            Self::Mask => "mask",
            Self::Emission => "emission",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
            Self::FaceProtect => "face-protect",
            Self::HairFlow => "hair-flow",
            Self::HairMask => "hair-mask",
            Self::BangMask => "bang-mask",
        }
    }

    /// Parses a canonical usage name.
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "base" => Self::Base,
            "normal" => Self::Normal,
            "metallic-roughness" => Self::MetallicRoughness,
            "mask" => Self::Mask,
            "emission" => Self::Emission,
            "roughness" => Self::Roughness,
            "metallic" => Self::Metallic,
            "face-protect" => Self::FaceProtect,
            "hair-flow" => Self::HairFlow,
            "hair-mask" => Self::HairMask,
            "bang-mask" => Self::BangMask,
            other => {
                return Err(Error::invalid_input(format!(
                    "styling: unknown texture usage `{other}`, expected one of {}",
                    TEXTURE_USAGES.join(", ")
                )));
            }
        })
    }
}

/// How a sampler treats coordinates outside `0..=1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapMode {
    /// Repeat the image every unit.
    Repeat,
    /// Clamp to the edge texel.
    Clamp,
    /// Mirror across every integer boundary.
    Mirror,
}

impl WrapMode {
    /// Canonical spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::Clamp => "clamp",
            Self::Mirror => "mirror",
        }
    }

    /// Parses a canonical wrap name.
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "repeat" => Self::Repeat,
            "clamp" => Self::Clamp,
            "mirror" => Self::Mirror,
            other => return Err(Error::invalid_input(format!("styling: unknown wrap mode `{other}`, expected repeat, clamp or mirror"))),
        })
    }
}

/// How a sampler filters between texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    /// Take the nearest texel.
    Nearest,
    /// Blend the four nearest texels.
    Linear,
}

impl FilterMode {
    /// Canonical spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::Linear => "linear",
        }
    }

    /// Parses a canonical filter name.
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "nearest" => Self::Nearest,
            "linear" => Self::Linear,
            other => return Err(Error::invalid_input(format!("styling: unknown filter `{other}`, expected nearest or linear"))),
        })
    }
}

/// One texture slot's assignment plus sampler settings.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureBinding {
    /// Index into the neutral document's embedded textures.
    pub texture: u16,
    /// Horizontal wrap.
    pub wrap_u: WrapMode,
    /// Vertical wrap.
    pub wrap_v: WrapMode,
    /// Magnification filter.
    pub filter: FilterMode,
    /// Channel a scalar usage reads; absent uses the usage default.
    pub channel: Option<char>,
}

/// Partial sampler update accompanying a texture binding assignment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextureBindingPatch {
    /// Replacement horizontal wrap.
    pub wrap_u: Option<WrapMode>,
    /// Replacement vertical wrap.
    pub wrap_v: Option<WrapMode>,
    /// Replacement filter.
    pub filter: Option<FilterMode>,
    /// Replacement scalar channel.
    pub channel: Option<char>,
}

impl TextureBindingPatch {
    /// Merges this patch into an existing binding or fresh defaults.
    pub fn apply(&self, texture: u16, existing: Option<&TextureBinding>) -> Result<TextureBinding, Error> {
        let mut binding = existing
            .filter(|binding| binding.texture == texture)
            .cloned()
            .unwrap_or(TextureBinding { texture, wrap_u: WrapMode::Repeat, wrap_v: WrapMode::Repeat, filter: FilterMode::Linear, channel: None });
        binding.texture = texture;
        if let Some(value) = self.wrap_u {
            binding.wrap_u = value;
        }
        if let Some(value) = self.wrap_v {
            binding.wrap_v = value;
        }
        if let Some(value) = self.filter {
            binding.filter = value;
        }
        if let Some(value) = self.channel {
            if !matches!(value, 'r' | 'g' | 'b' | 'a') {
                return Err(Error::invalid_input(format!("styling: channel must be r, g, b or a, got `{value}`")));
            }
            binding.channel = Some(value);
        }
        Ok(binding)
    }
}

/// Which boundaries the outline pass inks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OutlineSeams {
    /// Only the outer silhouette and depth discontinuities.
    Silhouette,
    /// Object boundaries (the historical toon outline) and silhouettes.
    Objects,
    /// Object and material-slot boundaries.
    Materials,
    /// Object, material and named face-group boundaries.
    Groups,
}

impl OutlineSeams {
    /// Canonical spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Silhouette => "silhouette",
            Self::Objects => "objects",
            Self::Materials => "materials",
            Self::Groups => "groups",
        }
    }

    /// Parses a canonical seams name.
    pub fn parse(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "silhouette" => Self::Silhouette,
            "objects" => Self::Objects,
            "materials" => Self::Materials,
            "groups" => Self::Groups,
            other => {
                return Err(Error::invalid_input(format!(
                    "styling: unknown outline seams `{other}`, expected silhouette, objects, materials or groups"
                )));
            }
        })
    }
}

/// Global outline settings.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineStyle {
    /// Whether outlines are drawn at all.
    pub enabled: bool,
    /// Ink colour as display bytes.
    pub color: [u8; 3],
    /// Stroke width in pixels at the reference distance.
    pub width: f32,
    /// Exponential distance scaling; zero keeps the width constant.
    pub distance_scale: f32,
    /// View distance where the stroke keeps its authored width, in millimetres.
    pub reference_distance: f32,
    /// Which boundaries produce ink.
    pub seams: OutlineSeams,
    /// independent silhouette (outer contour) switch. Absent legacy state derives from [`seams`].
    pub show_silhouette: bool,
    /// independent object boundary switch.
    pub show_object: bool,
    /// independent material-slot boundary switch.
    pub show_material: bool,
    /// independent face-group boundary switch.
    pub show_group: bool,
    /// independent occluder/depth-discontinuity line switch.
    pub show_occluder: bool,
    /// anti-aliased subpixel edge; false keeps the historical integer fill.
    pub aa: bool,
    /// Nearest view distance that draws ink, in millimetres.
    pub min_depth: Option<f32>,
    /// Farthest view distance that draws ink, in millimetres.
    pub max_depth: Option<f32>,
}

impl Default for OutlineStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            color: [26, 28, 34],
            width: 1.0,
            distance_scale: 0.0,
            reference_distance: 1000.0,
            seams: OutlineSeams::Objects,
            show_silhouette: true,
            show_object: true,
            show_material: false,
            show_group: false,
            show_occluder: false,
            aa: false,
            min_depth: None,
            max_depth: None,
        }
    }
}

impl OutlineStyle {
    /// Rejects settings that cannot draw deterministically.
    pub fn validate(&self) -> Result<(), Error> {
        if !self.width.is_finite() || self.width < 0.0 || self.width > 16.0 {
            return Err(Error::invalid_input(format!("styling: outline width must be inside 0..=16 pixels, got {}", self.width)));
        }
        if !self.distance_scale.is_finite() || self.distance_scale < 0.0 || self.distance_scale > 4.0 {
            return Err(Error::invalid_input(format!("styling: outline distanceScale must be inside 0..=4, got {}", self.distance_scale)));
        }
        if !self.reference_distance.is_finite() || self.reference_distance <= 0.0 {
            return Err(Error::invalid_input(format!(
                "styling: outline referenceDistance must be positive, got {}",
                self.reference_distance
            )));
        }
        for (name, value) in [("minDepth", self.min_depth), ("maxDepth", self.max_depth)] {
            if let Some(depth) = value
                && (!depth.is_finite() || depth < 0.0)
            {
                return Err(Error::invalid_input(format!("styling: outline {name} must be finite and non-negative, got {depth}")));
            }
        }
        if let (Some(min), Some(max)) = (self.min_depth, self.max_depth)
            && max < min
        {
            return Err(Error::invalid_input(format!("styling: outline maxDepth {max} is below minDepth {min}")));
        }
        Ok(())
    }
}

/// Partial outline update; absent members keep the current value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutlinePatch {
    /// Replacement enabled flag.
    pub enabled: Option<bool>,
    /// Replacement ink colour.
    pub color: Option<[u8; 3]>,
    /// Replacement stroke width.
    pub width: Option<f32>,
    /// Replacement distance scaling.
    pub distance_scale: Option<f32>,
    /// Replacement reference distance.
    pub reference_distance: Option<f32>,
    /// Replacement boundary mode.
    pub seams: Option<OutlineSeams>,
    /// independent silhouette switch.
    pub show_silhouette: Option<bool>,
    /// independent object boundary switch.
    pub show_object: Option<bool>,
    /// independent material boundary switch.
    pub show_material: Option<bool>,
    /// independent face-group boundary switch.
    pub show_group: Option<bool>,
    /// independent occluder boundary switch.
    pub show_occluder: Option<bool>,
    /// anti-aliased subpixel edge.
    pub aa: Option<bool>,
    /// Replacement nearest visible distance; present clears a previous range end.
    pub min_depth: Option<Option<f32>>,
    /// Replacement farthest visible distance.
    pub max_depth: Option<Option<f32>>,
}

impl OutlinePatch {
    /// Applies this patch over a base outline style and validates the result.
    pub fn apply(&self, base: &OutlineStyle) -> Result<OutlineStyle, Error> {
        let mut style = base.clone();
        if let Some(value) = self.enabled {
            style.enabled = value;
        }
        if let Some(value) = self.color {
            style.color = value;
        }
        if let Some(value) = self.width {
            style.width = value;
        }
        if let Some(value) = self.distance_scale {
            style.distance_scale = value;
        }
        if let Some(value) = self.reference_distance {
            style.reference_distance = value;
        }
        if let Some(value) = self.seams {
            style.seams = value;
            // A legacy cumulative mode re-derives the independent toggles, then
            // explicit switches below can override individual categories.
            style.show_silhouette = true;
            style.show_object = value >= OutlineSeams::Objects;
            style.show_material = value >= OutlineSeams::Materials;
            style.show_group = value >= OutlineSeams::Groups;
            style.show_occluder = false;
        }
        if let Some(value) = self.show_silhouette {
            style.show_silhouette = value;
        }
        if let Some(value) = self.show_object {
            style.show_object = value;
        }
        if let Some(value) = self.show_material {
            style.show_material = value;
        }
        if let Some(value) = self.show_group {
            style.show_group = value;
        }
        if let Some(value) = self.show_occluder {
            style.show_occluder = value;
        }
        if let Some(value) = self.aa {
            style.aa = value;
        }
        if let Some(value) = self.min_depth {
            style.min_depth = value;
        }
        if let Some(value) = self.max_depth {
            style.max_depth = value;
        }
        style.validate()?;
        Ok(style)
    }
}

/// One named face group's outline override.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupOutline {
    /// Definition the face group belongs to.
    pub definition: u32,
    /// Face group name.
    pub group: String,
    /// Partial override applied over the material and global outline.
    pub style: OutlinePatch,
}

/// One face corner reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CornerRef {
    /// Face id.
    pub face: u32,
    /// Corner index inside the face loop.
    pub corner: u32,
}

/// Authored normals of one definition, in local space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefinitionNormals {
    /// Per-corner normals keyed by `(face id, corner index)`.
    pub corners: BTreeMap<(u32, u32), [f32; 3]>,
    /// Per-vertex normals keyed by vertex id; corners without their own override use these.
    pub vertices: BTreeMap<u32, [f32; 3]>,
}

/// Linear HDR display settings; absent preserves the legacy sRGB-free path.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayStyle {
    /// Linear exposure factor before tone mapping (0..=8).
    pub exposure: f32,
    /// Apply the ACES-fitted filmic curve instead of direct sRGB encoding.
    pub tone_mapping: bool,
    /// Reserved bloom strength (0..=1); zero keeps the sharp buffer.
    pub bloom: f32,
    /// rectangular/area light width in cosine units; zero is a hard directional key.
    pub rect_light_width: f32,
    /// optional constant environment fill colour (linear RGB).
    pub environment: Option<[f32; 3]>,
}

impl Default for DisplayStyle {
    fn default() -> Self {
        Self { exposure: 1.0, tone_mapping: false, bloom: 0.0, rect_light_width: 0.0, environment: None }
    }
}

/// Named surface region weights (gloss/wetness overrides live here).
///
/// The hardware appearance contract samples one mask per region, so a region may
/// also carry the local replacements that the device applies inside that mask.
/// Every field is optional: an absent field inherits the shared surface and
/// never reaches the device, and `wetness` has no hardware input yet, so a
/// region that only sets wetness stays on the software path.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SurfaceRegion {
    /// Region name referenced by instance patches.
    pub name: String,
    /// Optional gloss multiplier for this region (0..=1).
    pub gloss: Option<f32>,
    /// Optional wetness override for this region (0..=1).
    pub wetness: Option<f32>,
    /// Canonical usage whose mask selects this region (defaults to `mask`).
    pub mask_usage: Option<TextureUsageStyle>,
    /// Mask channel that gates this region: `r`, `g`, `b` or `a`.
    pub mask_channel: Option<char>,
    /// Linear base colour replacement inside the mask.
    pub base_color: Option<[f32; 3]>,
    /// Broad-lobe roughness replacement (0.04..=1).
    pub roughness: Option<f32>,
    /// Specular scale multiplier inside the mask (0..=4).
    pub specular_scale: Option<f32>,
    /// Narrow-lobe roughness replacement (0.04..=1).
    pub narrow_roughness: Option<f32>,
    /// Narrow-lobe weight replacement (0..=1).
    pub narrow_weight: Option<f32>,
    /// Face protection weight (0..=1).
    pub face_protection: Option<f32>,
    /// Linear diffuse RGB gain inside the mask.
    pub diffuse_tint: Option<[f32; 3]>,
    /// Diffuse normal blend (0..=1).
    pub diffuse_normal_blend: Option<f32>,
    /// Identity of the patch that last authored the response fields above.
    pub patch: Option<String>,
}

/// Local response replacement one surface patch writes onto a named region.
///
/// A patch never carries mask information: the region owns its mask binding, and
/// a patch only changes how that masked area answers light. Removing a patch
/// returns the region to inheriting the shared surface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceResponse {
    /// Linear base colour replacement inside the mask.
    pub base_color: Option<[f32; 3]>,
    /// Broad-lobe roughness replacement (0.04..=1).
    pub roughness: Option<f32>,
    /// Specular scale multiplier inside the mask (0..=4).
    pub specular_scale: Option<f32>,
    /// Narrow-lobe roughness replacement (0.04..=1).
    pub narrow_roughness: Option<f32>,
    /// Narrow-lobe weight replacement (0..=1).
    pub narrow_weight: Option<f32>,
    /// Face protection weight (0..=1).
    pub face_protection: Option<f32>,
    /// Linear diffuse RGB gain inside the mask.
    pub diffuse_tint: Option<[f32; 3]>,
    /// Diffuse normal blend (0..=1).
    pub diffuse_normal_blend: Option<f32>,
}

impl SurfaceResponse {
    /// Whether this patch changes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Rejects values outside the range the hardware contract samples.
    pub fn validate(&self) -> Result<(), Error> {
        let unit = |value: Option<f32>| value.is_none_or(|value| value.is_finite() && (0.0..=1.0).contains(&value));
        let lobe = |value: Option<f32>| value.is_none_or(|value| value.is_finite() && (0.04..=1.0).contains(&value));
        let rgb = |value: Option<[f32; 3]>| value.is_none_or(|[r, g, b]| [r, g, b].into_iter().all(f32::is_finite));
        if !lobe(self.roughness) || !lobe(self.narrow_roughness) || !unit(self.narrow_weight) || !unit(self.face_protection) || !unit(self.diffuse_normal_blend)
            || !self.specular_scale.is_none_or(|value| value.is_finite() && (0.0..=4.0).contains(&value))
            || !rgb(self.base_color)
            || !rgb(self.diffuse_tint)
        {
            return Err(Error::invalid_input("surface patch value is outside its supported range"));
        }
        Ok(())
    }
}

/// Shared surface definition referenced by materials.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    /// Linear base colour.
    pub base_color: [f32; 3],
    /// Broad-lobe roughness (0.04..=1).
    pub roughness: f32,
    /// Enable the physical dual-lobe specular budget.
    pub physical_specular: bool,
    /// Narrow-lobe roughness (0.04..=1).
    pub narrow_roughness: f32,
    /// Narrow-lobe weight (0..=1).
    pub narrow_weight: f32,
    /// Diffuse model name: `soft` (continuous) or `stepped` (ramp).
    pub diffuse_model: String,
    /// Diffuse scattering amount (0..=1).
    pub scattering: f32,
    /// Named regions bound to masks.
    pub regions: Vec<SurfaceRegion>,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0],
            roughness: 0.5,
            physical_specular: false,
            narrow_roughness: 0.25,
            narrow_weight: 0.0,
            diffuse_model: "soft".into(),
            scattering: 0.0,
            regions: Vec::new(),
        }
    }
}

/// All Open3D styling extension data of one document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Styling {
    /// Per-material styles keyed by slot index.
    pub materials: BTreeMap<u16, MaterialStyle>,
    /// Per-material texture bindings keyed by slot, then canonical usage name.
    pub bindings: BTreeMap<u16, BTreeMap<String, TextureBinding>>,
    /// Global outline settings; absent means the default outline.
    pub outline: Option<OutlineStyle>,
    /// Per-material outline overrides.
    pub material_outlines: BTreeMap<u16, OutlinePatch>,
    /// Per-face-group outline overrides, in assignment order.
    pub group_outlines: Vec<GroupOutline>,
    /// Authored normals keyed by definition id.
    pub normals: BTreeMap<u32, DefinitionNormals>,
    /// Per-object material style overrides keyed by object id, then slot; each
    /// entry stores only the fields that object overrides.
    pub object_styles: BTreeMap<u32, BTreeMap<u16, ObjectStyleOverride>>,
    /// Optional exposure/tone-mapping display settings.
    pub display: Option<DisplayStyle>,
    /// Shared named surface definitions referenced by materials.
    pub surfaces: BTreeMap<String, Surface>,
}

impl Styling {
    /// Whether this document carries no styling at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty()
            && self.bindings.is_empty()
            && self.outline.is_none()
            && self.material_outlines.is_empty()
            && self.group_outlines.is_empty()
            && self.normals.is_empty()
            && self.object_styles.is_empty()
            && self.display.is_none()
            && self.surfaces.is_empty()
    }

    /// Whether any definition carries authored normals.
    #[must_use]
    pub fn has_custom_normals(&self) -> bool {
        self.normals.values().any(|normals| !normals.corners.is_empty() || !normals.vertices.is_empty())
    }

    /// The style of one slot, falling back to the neutral classic ramp.
    #[must_use]
    pub fn style_for(&self, slot: u16) -> MaterialStyle {
        let style = self.materials.get(&slot).cloned().unwrap_or_default();
        self.with_surface(style)
    }

    /// Applies the shared surface named by the style, if any.
    fn with_surface(&self, mut style: MaterialStyle) -> MaterialStyle {
        if let Some(name) = style.surface.as_ref() {
            if let Some(surface) = self.surfaces.get(name) {
                style.physical_specular = surface.physical_specular;
                style.narrow_roughness = surface.narrow_roughness;
                style.narrow_weight = surface.narrow_weight;
            }
        }
        style
    }

    /// Resolves the single effective material of one object/slot pair.
    ///
    /// The slot's base material (with its shared surface answer) is computed
    /// first, then the object's sparse override layers only the fields it set.
    /// Every consumer — CPU raster, GPU batches, change reports — reads the
    /// effective material through here or through [`Self::effective_material`].
    #[must_use]
    pub fn effective_style_for(&self, object: u32, slot: u16) -> MaterialStyle {
        let base = self.style_for(slot);
        let Some(override_) = self.object_override(object, slot) else {
            return base;
        };
        let merged = override_.patch.apply(Some(&base)).map(|style| self.with_surface(style)).unwrap_or(base);
        merged
    }

    /// Effective material of one object/slot, or `None` when neither the slot
    /// nor the object carries any styling (the neutral classic response).
    #[must_use]
    pub fn effective_material(&self, object: u32, slot: u16) -> Option<MaterialStyle> {
        if self.object_override(object, slot).is_none() && !self.materials.contains_key(&slot) {
            return None;
        }
        Some(self.effective_style_for(object, slot))
    }

    /// The shared surface one definition renders through.
    ///
    /// A missing surface is created from the slot's current physical answer, so
    /// binding a surface never changes how the material shades today; regions
    /// then add local replacements on top of it.
    pub fn surface_of_definition(&mut self, definition: u32, slot: u16) -> Result<String, Error> {
        let name = format!("definition:{definition}");
        if !self.surfaces.contains_key(&name) {
            let style = self.style_for(slot);
            self.surfaces.insert(
                name.clone(),
                Surface {
                    physical_specular: style.physical_specular,
                    narrow_roughness: style.narrow_roughness,
                    narrow_weight: style.narrow_weight,
                    ..Surface::default()
                },
            );
        }
        let entry = self.materials.entry(slot).or_default();
        if entry.surface.is_none() {
            entry.surface = Some(name.clone());
        }
        Ok(name)
    }

    /// Declares one mask-selected region on a definition's shared surface.
    ///
    /// Re-declaring the same name replaces that region's mask binding and clears
    /// any response a patch authored, so a re-declaration is always a fresh start.
    pub fn define_surface_region(&mut self, definition: u32, slot: u16, region: &str, mask_usage: TextureUsageStyle, mask_channel: char) -> Result<SurfaceRegion, Error> {
        if region.trim().is_empty() {
            return Err(Error::invalid_input("a surface region needs a name"));
        }
        if !matches!(mask_channel, 'r' | 'g' | 'b' | 'a') {
            return Err(Error::invalid_input(format!("surface region `{region}` has mask channel `{mask_channel}`, expected r, g, b or a")));
        }
        let surface = self.surface_of_definition(definition, slot)?;
        let surface = self.surfaces.get_mut(&surface).ok_or_else(|| Error::invalid_input(format!("styling: surface `{surface}` vanished")))?;
        let declared = SurfaceRegion {
            name: region.to_owned(),
            mask_usage: Some(mask_usage),
            mask_channel: Some(mask_channel),
            ..SurfaceRegion::default()
        };
        match surface.regions.iter_mut().find(|existing| existing.name == region) {
            Some(existing) => *existing = declared.clone(),
            None => surface.regions.push(declared.clone()),
        }
        Ok(declared)
    }

    /// Writes a local response patch onto one named region.
    ///
    /// The region is addressed by name because a shared surface belongs to the
    /// definition, not to an instance; an ambiguous or missing name is an error
    /// rather than a guess.
    pub fn set_surface_patch(&mut self, patch: &str, region: &str, response: &SurfaceResponse) -> Result<String, Error> {
        if patch.trim().is_empty() {
            return Err(Error::invalid_input("a surface patch needs an id"));
        }
        response.validate()?;
        let matches: Vec<&String> = self
            .surfaces
            .iter()
            .filter(|(_, surface)| surface.regions.iter().any(|candidate| candidate.name == region))
            .map(|(name, _)| name)
            .collect();
        let key = match matches.as_slice() {
            [one] => (*one).clone(),
            [] => return Err(Error::invalid_input(format!("no surface declares the region `{region}`"))),
            many => return Err(Error::invalid_input(format!("region `{region}` is declared by {} surfaces; names must be unique", many.len()))),
        };
        let surface = self.surfaces.get_mut(&key).ok_or_else(|| Error::invalid_input(format!("styling: surface vanished")))?.regions.iter_mut().find(|candidate| candidate.name == region).ok_or_else(|| Error::invalid_input(format!("styling: region `{region}` vanished")))?;
        if let Some(value) = response.base_color {
            surface.base_color = Some(value);
        }
        if let Some(value) = response.roughness {
            surface.roughness = Some(value);
        }
        if let Some(value) = response.specular_scale {
            surface.specular_scale = Some(value);
        }
        if let Some(value) = response.narrow_roughness {
            surface.narrow_roughness = Some(value);
        }
        if let Some(value) = response.narrow_weight {
            surface.narrow_weight = Some(value);
        }
        if let Some(value) = response.face_protection {
            surface.face_protection = Some(value);
        }
        if let Some(value) = response.diffuse_tint {
            surface.diffuse_tint = Some(value);
        }
        if let Some(value) = response.diffuse_normal_blend {
            surface.diffuse_normal_blend = Some(value);
        }
        surface.patch = Some(patch.to_owned());
        Ok(key)
    }

    /// Clears the response one patch authored, keeping region and mask.
    pub fn remove_surface_patch(&mut self, patch: &str) -> Result<bool, Error> {
        let mut removed = false;
        for surface in self.surfaces.values_mut() {
            for region in &mut surface.regions {
                if region.patch.as_deref() == Some(patch) {
                    region.base_color = None;
                    region.roughness = None;
                    region.specular_scale = None;
                    region.narrow_roughness = None;
                    region.narrow_weight = None;
                    region.face_protection = None;
                    region.diffuse_tint = None;
                    region.diffuse_normal_blend = None;
                    region.patch = None;
                    removed = true;
                }
            }
        }
        Ok(removed)
    }

    /// The sparse object/slot override record, if one was contributed.
    #[must_use]
    pub fn object_override(&self, object: u32, slot: u16) -> Option<&ObjectStyleOverride> {
        self.object_styles.get(&object).and_then(|slots| slots.get(&slot))
    }

    /// Effective material of one object/slot when that object carries an
    /// override (the slot base with the override layered on top).
    #[must_use]
    pub fn object_style(&self, object: u32, slot: u16) -> Option<MaterialStyle> {
        self.object_override(object, slot)?;
        Some(self.effective_style_for(object, slot))
    }

    /// Stores one sparse object/slot override; an empty patch removes the entry.
    pub fn set_object_override(&mut self, object: u32, slot: u16, override_: ObjectStyleOverride) {
        if override_.patch.is_empty() {
            self.clear_object_override(object, slot);
            return;
        }
        self.object_styles.entry(object).or_default().insert(slot, override_);
    }

    /// Removes one object/slot override so the object inherits the slot again.
    pub fn clear_object_override(&mut self, object: u32, slot: u16) -> bool {
        let Some(slots) = self.object_styles.get_mut(&object) else {
            return false;
        };
        let removed = slots.remove(&slot).is_some();
        if slots.is_empty() {
            self.object_styles.remove(&object);
        }
        removed
    }

    /// The global outline, falling back to the default.
    #[must_use]
    pub fn outline_style(&self) -> OutlineStyle {
        self.outline.clone().unwrap_or_default()
    }

    /// Resolves the effective outline of one material slot.
    pub fn resolved_material_outline(&self, slot: u16) -> Result<Option<OutlineStyle>, Error> {
        let Some(patch) = self.material_outlines.get(&slot)
        else {
            return Ok(None);
        };
        Ok(Some(patch.apply(&self.outline_style())?))
    }

    /// Resolves the effective outline of one face group.
    pub fn resolved_group_outline(&self, definition: u32, group: &str) -> Result<Option<OutlineStyle>, Error> {
        let Some(entry) = self.group_outlines.iter().find(|entry| entry.definition == definition && entry.group == group)
        else {
            return Ok(None);
        };
        // A group override layers over whichever material it lands on at render
        // time; here it layers over the global outline as its standalone view.
        Ok(Some(entry.style.apply(&self.outline_style())?))
    }

    /// Applies a material style patch to one slot.
    pub fn apply_material_style(&mut self, slot: u16, patch: &MaterialStylePatch) -> Result<MaterialStyle, Error> {
        let style = patch.apply(self.materials.get(&slot))?;
        // A per-region narrow peak needs its mask map; report the slot
        // and usage instead of silently shading a full-strength narrow lobe.
        if style.narrow_weight > 0.0 && self.binding(slot, TextureUsageStyle::Mask).is_none() {
            return Err(Error::invalid_input(format!(
                "styling: slot {slot} narrowWeight needs a mask texture binding (usage mask)"
            )));
        }
        self.materials.insert(slot, style.clone());
        Ok(style)
    }

    /// Records a sparse material style patch on one instance/slot and returns
    /// the resulting effective material.
    ///
    /// Only fields present in the patch become overrides; previously overridden
    /// fields stay, untouched fields keep inheriting from the slot base.
    ///
    /// # Errors
    /// The patch is invalid, the style is invalid, or a narrow peak lacks its mask binding.
    pub fn apply_object_style(&mut self, object: u32, slot: u16, patch: &MaterialStylePatch) -> Result<MaterialStyle, Error> {
        let mut merged = self.object_override(object, slot).map(|entry| entry.patch.clone()).unwrap_or_default();
        merged.overlay_newer(patch);
        let base = self.style_for(slot);
        let resolved = self.with_surface(merged.apply(Some(&base))?);
        if resolved.narrow_weight > 0.0 && self.binding(slot, TextureUsageStyle::Mask).is_none() {
            return Err(Error::invalid_input(format!(
                "styling: object {object} slot {slot} narrowWeight needs a mask texture binding (usage mask)"
            )));
        }
        self.set_object_override(object, slot, ObjectStyleOverride { patch: merged });
        Ok(resolved)
    }

    /// Assigns or clears a texture binding and its sampler settings.
    pub fn apply_texture_binding(
        &mut self,
        slot: u16,
        usage: TextureUsageStyle,
        texture: Option<u16>,
        patch: &TextureBindingPatch,
    ) -> Result<Option<TextureBinding>, Error> {
        let usage_name = usage.name();
        match texture {
            None => {
                if let Some(entry) = self.bindings.get_mut(&slot) {
                    entry.remove(usage_name);
                    if entry.is_empty() {
                        self.bindings.remove(&slot);
                    }
                }
                Ok(None)
            }
            Some(index) => {
                let existing = self.bindings.get(&slot).and_then(|entry| entry.get(usage_name));
                let binding = patch.apply(index, existing)?;
                self.bindings.entry(slot).or_default().insert(usage_name.to_owned(), binding.clone());
                Ok(Some(binding))
            }
        }
    }

    /// Looks up one stored texture binding.
    #[must_use]
    pub fn binding(&self, slot: u16, usage: TextureUsageStyle) -> Option<&TextureBinding> {
        self.bindings.get(&slot)?.get(usage.name())
    }

    /// Applies a global outline patch.
    pub fn apply_outline(&mut self, patch: &OutlinePatch) -> Result<OutlineStyle, Error> {
        let style = patch.apply(&self.outline_style())?;
        self.outline = Some(style.clone());
        Ok(style)
    }

    /// Sets or clears a material outline override.
    pub fn apply_material_outline(&mut self, slot: u16, patch: Option<&OutlinePatch>) -> Result<Option<OutlineStyle>, Error> {
        match patch {
            None => {
                self.material_outlines.remove(&slot);
                Ok(None)
            }
            Some(patch) => {
                let resolved = patch.apply(&self.outline_style())?;
                self.material_outlines.insert(slot, patch.clone());
                Ok(Some(resolved))
            }
        }
    }

    /// Sets or clears a face-group outline override.
    pub fn apply_group_outline(
        &mut self,
        definition: u32,
        group: &str,
        patch: Option<&OutlinePatch>,
    ) -> Result<Option<OutlineStyle>, Error> {
        self.group_outlines.retain(|entry| !(entry.definition == definition && entry.group == group));
        match patch {
            None => Ok(None),
            Some(patch) => {
                let resolved = patch.apply(&self.outline_style())?;
                self.group_outlines.push(GroupOutline { definition, group: group.to_owned(), style: patch.clone() });
                Ok(Some(resolved))
            }
        }
    }

    /// Encodes styling as a JSON value.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        let mut root = Map::new();
        if !self.materials.is_empty() {
            let mut materials = Map::new();
            for (slot, style) in &self.materials {
                materials.insert(slot.to_string(), material_style_to_json(style));
            }
            root.insert("materials".into(), Value::Object(materials));
        }
        if !self.bindings.is_empty() {
            let mut bindings = Map::new();
            for (slot, usages) in &self.bindings {
                let mut entry = Map::new();
                for (usage, binding) in usages {
                    entry.insert(usage.clone(), texture_binding_to_json(binding));
                }
                bindings.insert(slot.to_string(), Value::Object(entry));
            }
            root.insert("bindings".into(), Value::Object(bindings));
        }
        if let Some(outline) = &self.outline {
            root.insert("outline".into(), outline_style_to_json(outline));
        }
        if !self.material_outlines.is_empty() {
            let mut overrides = Map::new();
            for (slot, patch) in &self.material_outlines {
                overrides.insert(slot.to_string(), outline_patch_to_json(patch));
            }
            root.insert("materialOutlines".into(), Value::Object(overrides));
        }
        if !self.group_outlines.is_empty() {
            let entries = self
                .group_outlines
                .iter()
                .map(|entry| {
                    let mut object = Map::new();
                    object.insert("definition".into(), Value::from(entry.definition));
                    object.insert("group".into(), Value::String(entry.group.clone()));
                    object.insert("style".into(), outline_patch_to_json(&entry.style));
                    Value::Object(object)
                })
                .collect();
            root.insert("groupOutlines".into(), Value::Array(entries));
        }
        if !self.normals.is_empty() {
            let mut definitions = Map::new();
            for (definition, normals) in &self.normals {
                definitions.insert(definition.to_string(), definition_normals_to_json(normals));
            }
            root.insert("normals".into(), Value::Object(definitions));
        }
        if !self.object_styles.is_empty() {
            let mut objects = Map::new();
            for (object, slots) in &self.object_styles {
                let mut entry = Map::new();
                for (slot, style) in slots {
                    entry.insert(slot.to_string(), material_style_patch_to_json(&style.patch));
                }
                objects.insert(object.to_string(), Value::Object(entry));
            }
            root.insert("objectMaterials".into(), Value::Object(objects));
        }
        if let Some(display) = &self.display {
            let mut entry = Map::new();
            entry.insert("exposure".into(), Value::from(f64::from(display.exposure)));
            entry.insert("toneMapping".into(), Value::Bool(display.tone_mapping));
            entry.insert("bloom".into(), Value::from(f64::from(display.bloom)));
            entry.insert("rectLightWidth".into(), Value::from(f64::from(display.rect_light_width)));
            if let Some(env) = display.environment {
                entry.insert("environment".into(), serde_json::json!([env[0], env[1], env[2]]));
            }
            root.insert("display".into(), Value::Object(entry));
        }
        if !self.surfaces.is_empty() {
            let mut surfaces = Map::new();
            for (name, surface) in &self.surfaces {
                let mut entry = Map::new();
                entry.insert("baseColor".into(), serde_json::json!(surface.base_color));
                entry.insert("roughness".into(), Value::from(f64::from(surface.roughness)));
                entry.insert("physicalSpecular".into(), Value::Bool(surface.physical_specular));
                entry.insert("narrowRoughness".into(), Value::from(f64::from(surface.narrow_roughness)));
                entry.insert("narrowWeight".into(), Value::from(f64::from(surface.narrow_weight)));
                entry.insert("diffuseModel".into(), Value::String(surface.diffuse_model.clone()));
                entry.insert("scattering".into(), Value::from(f64::from(surface.scattering)));
                let regions = surface
                    .regions
                    .iter()
                    .map(|region| {
                        let mut value = Map::new();
                        value.insert("name".into(), Value::String(region.name.clone()));
                        if let Some(gloss) = region.gloss {
                            value.insert("gloss".into(), Value::from(f64::from(gloss)));
                        }
                        if let Some(wetness) = region.wetness {
                            value.insert("wetness".into(), Value::from(f64::from(wetness)));
                        }
                        if let Some(usage) = region.mask_usage {
                            value.insert("maskUsage".into(), Value::String(usage.name().to_owned()));
                        }
                        if let Some(channel) = region.mask_channel {
                            value.insert("maskChannel".into(), Value::String(channel.to_string()));
                        }
                        if let Some(rgb) = region.base_color {
                            value.insert("baseColor".into(), serde_json::json!(rgb));
                        }
                        if let Some(rgb) = region.diffuse_tint {
                            value.insert("diffuseTint".into(), serde_json::json!(rgb));
                        }
                        for (key, amount) in [
                            ("roughness", region.roughness),
                            ("specularScale", region.specular_scale),
                            ("narrowRoughness", region.narrow_roughness),
                            ("narrowWeight", region.narrow_weight),
                            ("faceProtection", region.face_protection),
                            ("diffuseNormalBlend", region.diffuse_normal_blend),
                        ] {
                            if let Some(amount) = amount {
                                value.insert(key.into(), Value::from(f64::from(amount)));
                            }
                        }
                        if let Some(patch) = region.patch.as_ref() {
                            value.insert("patch".into(), Value::String(patch.clone()));
                        }
                        Value::Object(value)
                    })
                    .collect();
                entry.insert("regions".into(), Value::Array(regions));
                surfaces.insert(name.clone(), Value::Object(entry));
            }
            root.insert("surfaces".into(), Value::Object(surfaces));
        }
        Value::Object(root)
    }

    /// Encodes styling as compact canonical JSON text.
    pub fn to_json_text(&self) -> Result<String, Error> {
        serde_json::to_string(&self.to_json_value()).map_err(|error| Error::invalid_input(format!("styling json: {error}")))
    }

    /// Decodes styling from the persisted `styling` member.
    pub fn from_json_value(value: &Value) -> Result<Self, Error> {
        let object = value.as_object().ok_or_else(|| Error::invalid_input("styling: expected an object"))?;
        let mut styling = Self::default();
        if let Some(materials) = object.get("materials") {
            for (slot, entry) in expect_object(materials, "styling.materials")? {
                let slot = parse_slot(slot)?;
                let style = material_style_from_json(entry)?;
                style.validate()?;
                styling.materials.insert(slot, style);
            }
        }
        if let Some(bindings) = object.get("bindings") {
            for (slot, entry) in expect_object(bindings, "styling.bindings")? {
                let slot = parse_slot(slot)?;
                let mut usages = BTreeMap::new();
                for (usage, binding) in expect_object(entry, "styling.bindings.slot")? {
                    TextureUsageStyle::parse(usage)?;
                    usages.insert(usage.clone(), texture_binding_from_json(binding)?);
                }
                if !usages.is_empty() {
                    styling.bindings.insert(slot, usages);
                }
            }
        }
        if let Some(outline) = object.get("outline") {
            let style = outline_style_from_json(outline)?;
            style.validate()?;
            styling.outline = Some(style);
        }
        if let Some(overrides) = object.get("materialOutlines") {
            for (slot, entry) in expect_object(overrides, "styling.materialOutlines")? {
                let slot = parse_slot(slot)?;
                let patch = outline_patch_from_json(entry)?;
                patch.apply(&styling.outline_style())?;
                styling.material_outlines.insert(slot, patch);
            }
        }
        if let Some(entries) = object.get("groupOutlines") {
            let array = entries.as_array().ok_or_else(|| Error::invalid_input("styling.groupOutlines: expected an array"))?;
            for entry in array {
                let fields = entry.as_object().ok_or_else(|| Error::invalid_input("styling.groupOutlines: expected objects"))?;
                let definition = fields
                    .get("definition")
                    .and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or_else(|| Error::invalid_input("styling.groupOutlines: missing definition"))?;
                let group = fields
                    .get("group")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::invalid_input("styling.groupOutlines: missing group"))?
                    .to_owned();
                let patch = outline_patch_from_json(fields.get("style").unwrap_or(&Value::Null))?;
                patch.apply(&styling.outline_style())?;
                styling.group_outlines.push(GroupOutline { definition, group, style: patch });
            }
        }
        if let Some(normals) = object.get("normals") {
            for (definition, entry) in expect_object(normals, "styling.normals")? {
                let definition = parse_definition(definition)?;
                styling.normals.insert(definition, definition_normals_from_json(entry)?);
            }
        }
        let mut legacy_object_styles: Vec<(u32, u16, MaterialStyle)> = Vec::new();
        if let Some(objects) = object.get("objectMaterials") {
            for (object, entry) in expect_object(objects, "styling.objectMaterials")? {
                let object = parse_definition(object)?;
                let mut slots = BTreeMap::new();
                for (slot, value) in expect_object(entry, "styling.objectMaterials.object")? {
                    let slot = parse_slot(slot)?;
                    if is_legacy_frozen_object_style(value) {
                        // Legacy documents froze all fields of an object override.
                        // Keep the value and later reduce it to only the fields
                        // that actually differ from the slot's base response.
                        let style = material_style_from_json(value)?;
                        style.validate()?;
                        legacy_object_styles.push((object, slot, style));
                        continue;
                    }
                    let patch = material_style_patch_from_json(value)?;
                    if patch.is_empty() {
                        continue;
                    }
                    slots.insert(slot, ObjectStyleOverride { patch });
                }
                if !slots.is_empty() {
                    styling.object_styles.insert(object, slots);
                }
            }
        }
        if let Some(display) = object.get("display") {
            let fields = expect_object(display, "styling.display")?;
            let exposure = match fields.get("exposure") {
                Some(value) if !value.is_null() => number(value, "styling.display.exposure")?,
                _ => 1.0,
            };
            if !(0.0..=8.0).contains(&exposure) {
                return Err(Error::invalid_input("styling.display.exposure: must be within 0..=8"));
            }
            let bloom = match fields.get("bloom") {
                Some(value) if !value.is_null() => number(value, "styling.display.bloom")?,
                _ => 0.0,
            };
            if !(0.0..=1.0).contains(&bloom) {
                return Err(Error::invalid_input("styling.display.bloom: must be within 0..=1"));
            }
            let rect_light_width = match fields.get("rectLightWidth") {
                Some(value) if !value.is_null() => number(value, "styling.display.rectLightWidth")?,
                _ => 0.0,
            };
            if !(0.0..=2.0).contains(&rect_light_width) {
                return Err(Error::invalid_input("styling.display.rectLightWidth: must be within 0..=2"));
            }
            let environment = match fields.get("environment") {
                Some(Value::Array(values)) if values.len() == 3 => Some([
                    number(&values[0], "styling.display.environment[0]")?,
                    number(&values[1], "styling.display.environment[1]")?,
                    number(&values[2], "styling.display.environment[2]")?,
                ]),
                Some(Value::Null) | None => None,
                _ => return Err(Error::invalid_input("styling.display.environment: expected three numbers")),
            };
            let tone_mapping = fields.get("toneMapping").and_then(Value::as_bool).unwrap_or(false);
            styling.display = Some(DisplayStyle { exposure, tone_mapping, bloom, rect_light_width, environment });
        }
        if let Some(surfaces) = object.get("surfaces") {
            for (name, entry) in expect_object(surfaces, "styling.surfaces")? {
                let fields = expect_object(entry, "styling.surfaces.surface")?;
                let base_color = match fields.get("baseColor") {
                    Some(Value::Array(values)) if values.len() == 3 => [
                        number(&values[0], "styling.surfaces.baseColor[0]")?,
                        number(&values[1], "styling.surfaces.baseColor[1]")?,
                        number(&values[2], "styling.surfaces.baseColor[2]")?,
                    ],
                    _ => [1.0, 1.0, 1.0],
                };
                let roughness = optional_number(fields, "roughness", 0.5, "styling.surfaces.roughness")?;
                let narrow_roughness = optional_number(fields, "narrowRoughness", 0.25, "styling.surfaces.narrowRoughness")?;
                let narrow_weight = optional_number(fields, "narrowWeight", 0.0, "styling.surfaces.narrowWeight")?;
                let scattering = optional_number(fields, "scattering", 0.0, "styling.surfaces.scattering")?;
                if !(0.04..=1.0).contains(&roughness)
                    || !(0.04..=1.0).contains(&narrow_roughness)
                    || !(0.0..=1.0).contains(&narrow_weight)
                    || !(0.0..=1.0).contains(&scattering)
                {
                    return Err(Error::invalid_input(format!("styling.surfaces.{name}: parameter out of range")));
                }
                let diffuse_model = fields.get("diffuseModel").and_then(Value::as_str).unwrap_or("soft").to_owned();
                if diffuse_model != "soft" && diffuse_model != "stepped" {
                    return Err(Error::invalid_input(format!("styling.surfaces.{name}.diffuseModel: expected soft or stepped")));
                }
                let mut regions = Vec::new();
                if let Some(Value::Array(entries)) = fields.get("regions") {
                    for region in entries {
                        let region = expect_object(region, "styling.surfaces.regions")?;
                        let region_name = region
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or_else(|| Error::invalid_input(format!("styling.surfaces.{name}.regions: missing name")))?
                            .to_owned();
                        let gloss = match region.get("gloss") {
                            Some(value) if !value.is_null() => Some(number(value, "styling.surfaces.regions.gloss")?),
                            _ => None,
                        };
                        let wetness = match region.get("wetness") {
                            Some(value) if !value.is_null() => Some(number(value, "styling.surfaces.regions.wetness")?),
                            _ => None,
                        };
                        if gloss.is_some_and(|value| !(0.0..=1.0).contains(&value))
                            || wetness.is_some_and(|value| !(0.0..=1.0).contains(&value))
                        {
                            return Err(Error::invalid_input(format!("styling.surfaces.{name}.regions.{region_name}: value out of range")));
                        }
                        let mask_usage = match region.get("maskUsage") {
                            Some(value) if !value.is_null() => {
                                let text = value.as_str().ok_or_else(|| {
                                    Error::invalid_input(format!("styling.surfaces.{name}.regions.{region_name}.maskUsage: expected a usage name"))
                                })?;
                                Some(TextureUsageStyle::parse(text)?)
                            }
                            _ => None,
                        };
                        let mask_channel = match region.get("maskChannel") {
                            Some(value) if !value.is_null() => {
                                let text = value.as_str().unwrap_or_default();
                                let mut chars = text.chars();
                                match (chars.next(), chars.next()) {
                                    (Some(channel @ ('r' | 'g' | 'b' | 'a')), None) => Some(channel),
                                    _ => {
                                        return Err(Error::invalid_input(format!(
                                            "styling.surfaces.{name}.regions.{region_name}.maskChannel: expected r, g, b or a"
                                        )));
                                    }
                                }
                            }
                            _ => None,
                        };
                        let rgb_field = |key: &str| -> Result<Option<[f32; 3]>, Error> {
                            match region.get(key) {
                                Some(Value::Array(values)) if values.len() == 3 => Ok(Some([
                                    number(&values[0], &format!("styling.surfaces.regions.{key}[0]"))?,
                                    number(&values[1], &format!("styling.surfaces.regions.{key}[1]"))?,
                                    number(&values[2], &format!("styling.surfaces.regions.{key}[2]"))?,
                                ])),
                                Some(value) if !value.is_null() => {
                                    Err(Error::invalid_input(format!("styling.surfaces.{name}.regions.{region_name}.{key}: expected three numbers")))
                                }
                                _ => Ok(None),
                            }
                        };
                        let optional = |key: &str| -> Result<Option<f32>, Error> {
                            match region.get(key) {
                                Some(value) if !value.is_null() => Ok(Some(number(value, &format!("styling.surfaces.regions.{key}"))?)),
                                _ => Ok(None),
                            }
                        };
                        let base_color = rgb_field("baseColor")?;
                        let diffuse_tint = rgb_field("diffuseTint")?;
                        let roughness = optional("roughness")?;
                        let specular_scale = optional("specularScale")?;
                        let narrow_roughness = optional("narrowRoughness")?;
                        let narrow_weight = optional("narrowWeight")?;
                        let face_protection = optional("faceProtection")?;
                        let diffuse_normal_blend = optional("diffuseNormalBlend")?;
                        let patch = match region.get("patch") {
                            Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
                            Some(Value::Null) | None => None,
                            Some(_) => return Err(Error::invalid_input(format!("styling.surfaces.{name}.regions.{region_name}.patch must be a non-empty string"))),
                        };
                        let unit = |value: Option<f32>| value.is_none_or(|value| (0.0..=1.0).contains(&value));
                        let lobe = |value: Option<f32>| value.is_none_or(|value| (0.04..=1.0).contains(&value));
                        if !unit(gloss)
                            || !unit(wetness)
                            || !lobe(roughness)
                            || !lobe(narrow_roughness)
                            || !unit(narrow_weight)
                            || !unit(face_protection)
                            || !unit(diffuse_normal_blend)
                            || !specular_scale.is_none_or(|value| (0.0..=4.0).contains(&value))
                            || !base_color.is_none_or(|rgb| rgb.into_iter().all(|value| (0.0..=1.0).contains(&value)))
                            || !diffuse_tint.is_none_or(|rgb| rgb.into_iter().all(|value| (0.0..=4.0).contains(&value)))
                        {
                            return Err(Error::invalid_input(format!("styling.surfaces.{name}.regions.{region_name}: value out of range")));
                        }
                        regions.push(SurfaceRegion {
                            name: region_name,
                            gloss,
                            wetness,
                            mask_usage,
                            mask_channel,
                            base_color,
                            roughness,
                            specular_scale,
                            narrow_roughness,
                            narrow_weight,
                            face_protection,
                            diffuse_tint,
                            diffuse_normal_blend,
                            patch,
                        });
                    }
                }
                styling.surfaces.insert(
                    name.clone(),
                    Surface {
                        base_color,
                        roughness,
                        physical_specular: fields.get("physicalSpecular").and_then(Value::as_bool).unwrap_or(false),
                        narrow_roughness,
                        narrow_weight,
                        diffuse_model,
                        scattering,
                        regions,
                    },
                );
            }
        }
        for (object, slot, full) in legacy_object_styles {
            let base = styling.style_for(slot);
            let patch = MaterialStylePatch::diff_from(&full, &base);
            if patch.is_empty() {
                continue;
            }
            let resolved = styling.with_surface(patch.apply(Some(&base))?);
            if resolved.narrow_weight > 0.0 && styling.binding(slot, TextureUsageStyle::Mask).is_none() {
                return Err(Error::invalid_input(format!(
                    "styling: object {object} slot {slot} narrowWeight needs a mask texture binding (usage mask)"
                )));
            }
            styling.set_object_override(object, slot, ObjectStyleOverride { patch });
        }
        Ok(styling)
    }
}

fn expect_object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, Error> {
    value.as_object().ok_or_else(|| Error::invalid_input(format!("{what}: expected an object")))
}

fn parse_slot(text: &str) -> Result<u16, Error> {
    text.parse::<u16>().map_err(|_| Error::invalid_input(format!("styling: invalid material slot `{text}`")))
}

fn parse_definition(text: &str) -> Result<u32, Error> {
    text.parse::<u32>().map_err(|_| Error::invalid_input(format!("styling: invalid definition id `{text}`")))
}

fn number(value: &Value, what: &str) -> Result<f32, Error> {
    let number = value.as_f64().ok_or_else(|| Error::invalid_input(format!("styling: {what} must be a number")))?;
    let float = number as f32;
    if !float.is_finite() {
        return Err(Error::invalid_input(format!("styling: {what} must be finite")));
    }
    Ok(float)
}

fn optional_number(object: &Map<String, Value>, key: &str, default: f32, what: &str) -> Result<f32, Error> {
    match object.get(key) {
        Some(value) if !value.is_null() => number(value, what),
        _ => Ok(default),
    }
}

fn optional_number_opt(object: &Map<String, Value>, key: &str, what: &str) -> Result<Option<f32>, Error> {
    match object.get(key) {
        Some(value) if !value.is_null() => number(value, what).map(Some),
        _ => Ok(None),
    }
}

fn bool_or(object: &Map<String, Value>, key: &str, default: bool) -> Result<bool, Error> {
    match object.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(Error::invalid_input(format!("styling: {key} must be a boolean"))),
        None => Ok(default),
    }
}

fn numbers<const N: usize>(value: &Value, what: &str) -> Result<[f32; N], Error> {
    let array = value.as_array().ok_or_else(|| Error::invalid_input(format!("styling: {what} must be an array of {N} numbers")))?;
    if array.len() != N {
        return Err(Error::invalid_input(format!("styling: {what} must have {N} entries, got {}", array.len())));
    }
    let mut out = [0.0f32; N];
    for (index, entry) in array.iter().enumerate() {
        out[index] = number(entry, what)?;
    }
    Ok(out)
}

fn float_numbers(value: &Value, what: &str) -> Result<Vec<f32>, Error> {
    let array = value.as_array().ok_or_else(|| Error::invalid_input(format!("styling: {what} must be an array of numbers")))?;
    array.iter().map(|entry| number(entry, what)).collect()
}

fn optional_numbers<const N: usize>(object: &Map<String, Value>, key: &str, what: &str) -> Result<Option<[f32; N]>, Error> {
    match object.get(key) {
        Some(value) if !value.is_null() => numbers::<N>(value, what).map(Some),
        _ => Ok(None),
    }
}

fn optional_floats(object: &Map<String, Value>, key: &str, what: &str) -> Result<Option<Vec<f32>>, Error> {
    match object.get(key) {
        Some(value) if !value.is_null() => float_numbers(value, what).map(Some),
        _ => Ok(None),
    }
}

fn color_bytes(value: &Value, what: &str) -> Result<[u8; 3], Error> {
    let array = value.as_array().ok_or_else(|| Error::invalid_input(format!("styling: {what} must be three bytes")))?;
    if array.len() != 3 {
        return Err(Error::invalid_input(format!("styling: {what} must have three entries")));
    }
    let mut out = [0u8; 3];
    for (index, entry) in array.iter().enumerate() {
        let byte = entry.as_u64().and_then(|value| u8::try_from(value).ok()).ok_or_else(|| {
            Error::invalid_input(format!("styling: {what} must be bytes inside 0..=255"))
        })?;
        out[index] = byte;
    }
    Ok(out)
}

fn float_array<const N: usize>(values: [f32; N]) -> Value {
    Value::Array(values.iter().map(|value| json!(*value)).collect())
}

fn float_vec(values: &[f32]) -> Value {
    Value::Array(values.iter().map(|value| json!(*value)).collect())
}

fn bytes_array(values: [u8; 3]) -> Value {
    Value::Array(values.iter().map(|value| json!(*value)).collect())
}

fn material_style_to_json(style: &MaterialStyle) -> Value {
    let mut object = Map::new();
    object.insert("class".into(), Value::String(style.class.name().to_owned()));
    object.insert("bands".into(), float_vec(&style.bands));
    object.insert("bandGains".into(), float_vec(&style.band_gains));
    object.insert("shadowTint".into(), float_array(style.shadow_tint));
    object.insert("rimColor".into(), float_array(style.rim_color));
    object.insert("rimStrength".into(), json!(style.rim_strength));
    object.insert("rimPower".into(), json!(style.rim_power));
    object.insert("specularColor".into(), float_array(style.specular_color));
    object.insert("specularStrength".into(), json!(style.specular_strength));
    object.insert("specularPower".into(), json!(style.specular_power));
    object.insert("emission".into(), float_array(style.emission));
    object.insert("emissionStrength".into(), json!(style.emission_strength));
    object.insert("backlight".into(), json!(style.backlight));
    object.insert("backlightColor".into(), float_array(style.backlight_color));
    object.insert("transparencyCutoff".into(), json!(style.transparency_cutoff));
    object.insert("maskFloor".into(), json!(style.mask_floor));
    object.insert("doubleSided".into(), Value::Bool(style.double_sided));
    object.insert("faceShadow".into(), json!(style.face_shadow));
    object.insert("faceSoftness".into(), json!(style.face_softness));
    object.insert("faceProtect".into(), json!(style.face_protect));
    object.insert("bangStrength".into(), json!(style.bang_strength));
    object.insert("hairAniso".into(), json!(style.hair_aniso));
    object.insert("hairSecondary".into(), json!(style.hair_secondary));
    object.insert("hairOffset".into(), json!(style.hair_offset));
    object.insert("hairRoot".into(), json!(style.hair_root));
    object.insert("hairTip".into(), json!(style.hair_tip));
    object.insert("hairTransmission".into(), json!(style.hair_transmission));
    object.insert("eyeSecondary".into(), Value::Bool(style.eye_secondary));
    object.insert("physicalSpecular".into(), Value::Bool(style.physical_specular));
    object.insert("narrowRoughness".into(), json!(style.narrow_roughness));
    object.insert("narrowWeight".into(), json!(style.narrow_weight));
    object.insert("wetness".into(), json!(style.wetness));
    if let Some(surface) = &style.surface {
        object.insert("surface".into(), Value::String(surface.clone()));
    }
    Value::Object(object)
}

fn material_style_from_json(value: &Value) -> Result<MaterialStyle, Error> {
    let object = expect_object(value, "styling.materials.slot")?;
    let class = match object.get("class") {
        Some(Value::String(name)) => ShadingClass::parse(name)?,
        Some(_) => return Err(Error::invalid_input("styling: shading class must be a string")),
        None => ShadingClass::Classic,
    };
    let defaults = MaterialStyle::of(class);
    let style = MaterialStyle {
        class,
        bands: optional_floats(object, "bands", "bands")?.unwrap_or(defaults.bands),
        band_gains: optional_floats(object, "bandGains", "bandGains")?.unwrap_or(defaults.band_gains),
        shadow_tint: optional_numbers::<3>(object, "shadowTint", "shadowTint")?.unwrap_or(defaults.shadow_tint),
        rim_color: optional_numbers::<3>(object, "rimColor", "rimColor")?.unwrap_or(defaults.rim_color),
        rim_strength: optional_number(object, "rimStrength", defaults.rim_strength, "rimStrength")?,
        rim_power: optional_number(object, "rimPower", defaults.rim_power, "rimPower")?,
        specular_color: optional_numbers::<3>(object, "specularColor", "specularColor")?.unwrap_or(defaults.specular_color),
        specular_strength: optional_number(object, "specularStrength", defaults.specular_strength, "specularStrength")?,
        specular_power: optional_number(object, "specularPower", defaults.specular_power, "specularPower")?,
        emission: optional_numbers::<3>(object, "emission", "emission")?.unwrap_or(defaults.emission),
        emission_strength: optional_number(object, "emissionStrength", defaults.emission_strength, "emissionStrength")?,
        backlight: optional_number(object, "backlight", defaults.backlight, "backlight")?,
        backlight_color: optional_numbers::<3>(object, "backlightColor", "backlightColor")?.unwrap_or(defaults.backlight_color),
        transparency_cutoff: optional_number(object, "transparencyCutoff", defaults.transparency_cutoff, "transparencyCutoff")?,
        mask_floor: optional_number(object, "maskFloor", defaults.mask_floor, "maskFloor")?,
        double_sided: match object.get("doubleSided") {
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(Error::invalid_input("styling: doubleSided must be a boolean")),
            None => defaults.double_sided,
        },
        face_shadow: optional_number(object, "faceShadow", defaults.face_shadow, "faceShadow")?,
        face_softness: optional_number(object, "faceSoftness", defaults.face_softness, "faceSoftness")?,
        face_protect: optional_number(object, "faceProtect", defaults.face_protect, "faceProtect")?,
        bang_strength: optional_number(object, "bangStrength", defaults.bang_strength, "bangStrength")?,
        hair_aniso: optional_number(object, "hairAniso", defaults.hair_aniso, "hairAniso")?,
        hair_secondary: optional_number(object, "hairSecondary", defaults.hair_secondary, "hairSecondary")?,
        hair_offset: optional_number(object, "hairOffset", defaults.hair_offset, "hairOffset")?,
        hair_root: optional_number(object, "hairRoot", defaults.hair_root, "hairRoot")?,
        hair_tip: optional_number(object, "hairTip", defaults.hair_tip, "hairTip")?,
        hair_transmission: optional_number(object, "hairTransmission", defaults.hair_transmission, "hairTransmission")?,
        eye_secondary: match object.get("eyeSecondary") {
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(Error::invalid_input("styling: eyeSecondary must be a boolean")),
            None => defaults.eye_secondary,
        },
        physical_specular: match object.get("physicalSpecular") {
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(Error::invalid_input("styling: physicalSpecular must be a boolean")),
            None => defaults.physical_specular,
        },
        narrow_roughness: optional_number(object, "narrowRoughness", defaults.narrow_roughness, "narrowRoughness")?,
        narrow_weight: optional_number(object, "narrowWeight", defaults.narrow_weight, "narrowWeight")?,
        wetness: optional_number(object, "wetness", defaults.wetness, "wetness")?,
        surface: match object.get("surface") {
            Some(Value::String(name)) => Some(name.clone()),
            Some(Value::Null) | None => None,
            Some(_) => return Err(Error::invalid_input("styling: surface must be a string")),
        },
    };
    Ok(style)
}

/// Whether a stored object material record is one of the legacy frozen
/// overrides that wrote every material field, rather than a sparse patch.
fn is_legacy_frozen_object_style(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() >= 12 && object.contains_key("class") && object.contains_key("bands") && object.contains_key("bandGains")
    })
}

/// Serialises a sparse material patch: only set fields are written.
fn material_style_patch_to_json(patch: &MaterialStylePatch) -> Value {
    let mut object = Map::new();
    if let Some(value) = patch.class {
        object.insert("class".into(), Value::String(value.name().to_owned()));
    }
    if let Some(value) = &patch.bands {
        object.insert("bands".into(), float_vec(value));
    }
    if let Some(value) = &patch.band_gains {
        object.insert("bandGains".into(), float_vec(value));
    }
    if let Some(value) = patch.shadow_tint {
        object.insert("shadowTint".into(), float_array(value));
    }
    if let Some(value) = patch.rim_color {
        object.insert("rimColor".into(), float_array(value));
    }
    if let Some(value) = patch.rim_strength {
        object.insert("rimStrength".into(), json!(value));
    }
    if let Some(value) = patch.rim_power {
        object.insert("rimPower".into(), json!(value));
    }
    if let Some(value) = patch.specular_color {
        object.insert("specularColor".into(), float_array(value));
    }
    if let Some(value) = patch.specular_strength {
        object.insert("specularStrength".into(), json!(value));
    }
    if let Some(value) = patch.specular_power {
        object.insert("specularPower".into(), json!(value));
    }
    if let Some(value) = patch.emission {
        object.insert("emission".into(), float_array(value));
    }
    if let Some(value) = patch.emission_strength {
        object.insert("emissionStrength".into(), json!(value));
    }
    if let Some(value) = patch.backlight {
        object.insert("backlight".into(), json!(value));
    }
    if let Some(value) = patch.backlight_color {
        object.insert("backlightColor".into(), float_array(value));
    }
    if let Some(value) = patch.transparency_cutoff {
        object.insert("transparencyCutoff".into(), json!(value));
    }
    if let Some(value) = patch.mask_floor {
        object.insert("maskFloor".into(), json!(value));
    }
    if let Some(value) = patch.double_sided {
        object.insert("doubleSided".into(), Value::Bool(value));
    }
    if let Some(value) = patch.face_shadow {
        object.insert("faceShadow".into(), json!(value));
    }
    if let Some(value) = patch.face_softness {
        object.insert("faceSoftness".into(), json!(value));
    }
    if let Some(value) = patch.face_protect {
        object.insert("faceProtect".into(), json!(value));
    }
    if let Some(value) = patch.bang_strength {
        object.insert("bangStrength".into(), json!(value));
    }
    if let Some(value) = patch.hair_aniso {
        object.insert("hairAniso".into(), json!(value));
    }
    if let Some(value) = patch.hair_secondary {
        object.insert("hairSecondary".into(), json!(value));
    }
    if let Some(value) = patch.hair_offset {
        object.insert("hairOffset".into(), json!(value));
    }
    if let Some(value) = patch.hair_root {
        object.insert("hairRoot".into(), json!(value));
    }
    if let Some(value) = patch.hair_tip {
        object.insert("hairTip".into(), json!(value));
    }
    if let Some(value) = patch.hair_transmission {
        object.insert("hairTransmission".into(), json!(value));
    }
    if let Some(value) = patch.eye_secondary {
        object.insert("eyeSecondary".into(), Value::Bool(value));
    }
    if let Some(value) = patch.physical_specular {
        object.insert("physicalSpecular".into(), Value::Bool(value));
    }
    if let Some(value) = patch.narrow_roughness {
        object.insert("narrowRoughness".into(), json!(value));
    }
    if let Some(value) = patch.narrow_weight {
        object.insert("narrowWeight".into(), json!(value));
    }
    if let Some(value) = patch.wetness {
        object.insert("wetness".into(), json!(value));
    }
    if let Some(value) = &patch.surface {
        object.insert("surface".into(), Value::String(value.clone()));
    }
    Value::Object(object)
}

/// Parses a sparse object material patch; absent fields stay inheriting.
fn material_style_patch_from_json(value: &Value) -> Result<MaterialStylePatch, Error> {
    let object = expect_object(value, "styling.objectMaterials.slot")?;
    let optional_bool = |key: &str| -> Result<Option<bool>, Error> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(Error::invalid_input(format!("styling: {key} must be a boolean"))),
        }
    };
    Ok(MaterialStylePatch {
        class: match object.get("class") {
            Some(Value::String(name)) => Some(ShadingClass::parse(name)?),
            Some(Value::Null) | None => None,
            Some(_) => return Err(Error::invalid_input("styling: shading class must be a string")),
        },
        bands: optional_floats(object, "bands", "bands")?,
        band_gains: optional_floats(object, "bandGains", "bandGains")?,
        shadow_tint: optional_numbers::<3>(object, "shadowTint", "shadowTint")?,
        rim_color: optional_numbers::<3>(object, "rimColor", "rimColor")?,
        rim_strength: optional_number_opt(object, "rimStrength", "rimStrength")?,
        rim_power: optional_number_opt(object, "rimPower", "rimPower")?,
        specular_color: optional_numbers::<3>(object, "specularColor", "specularColor")?,
        specular_strength: optional_number_opt(object, "specularStrength", "specularStrength")?,
        specular_power: optional_number_opt(object, "specularPower", "specularPower")?,
        emission: optional_numbers::<3>(object, "emission", "emission")?,
        emission_strength: optional_number_opt(object, "emissionStrength", "emissionStrength")?,
        backlight: optional_number_opt(object, "backlight", "backlight")?,
        backlight_color: optional_numbers::<3>(object, "backlightColor", "backlightColor")?,
        transparency_cutoff: optional_number_opt(object, "transparencyCutoff", "transparencyCutoff")?,
        mask_floor: optional_number_opt(object, "maskFloor", "maskFloor")?,
        double_sided: optional_bool("doubleSided")?,
        face_shadow: optional_number_opt(object, "faceShadow", "faceShadow")?,
        face_softness: optional_number_opt(object, "faceSoftness", "faceSoftness")?,
        face_protect: optional_number_opt(object, "faceProtect", "faceProtect")?,
        bang_strength: optional_number_opt(object, "bangStrength", "bangStrength")?,
        hair_aniso: optional_number_opt(object, "hairAniso", "hairAniso")?,
        hair_secondary: optional_number_opt(object, "hairSecondary", "hairSecondary")?,
        hair_offset: optional_number_opt(object, "hairOffset", "hairOffset")?,
        hair_root: optional_number_opt(object, "hairRoot", "hairRoot")?,
        hair_tip: optional_number_opt(object, "hairTip", "hairTip")?,
        hair_transmission: optional_number_opt(object, "hairTransmission", "hairTransmission")?,
        eye_secondary: optional_bool("eyeSecondary")?,
        physical_specular: optional_bool("physicalSpecular")?,
        narrow_roughness: optional_number_opt(object, "narrowRoughness", "narrowRoughness")?,
        narrow_weight: optional_number_opt(object, "narrowWeight", "narrowWeight")?,
        wetness: optional_number_opt(object, "wetness", "wetness")?,
        surface: match object.get("surface") {
            Some(Value::String(name)) => Some(name.clone()),
            Some(Value::Null) | None => None,
            Some(_) => return Err(Error::invalid_input("styling: surface must be a string")),
        },
    })
}

fn texture_binding_to_json(binding: &TextureBinding) -> Value {
    let mut object = Map::new();
    object.insert("texture".into(), Value::from(binding.texture));
    object.insert("wrapU".into(), Value::String(binding.wrap_u.name().to_owned()));
    object.insert("wrapV".into(), Value::String(binding.wrap_v.name().to_owned()));
    object.insert("filter".into(), Value::String(binding.filter.name().to_owned()));
    if let Some(channel) = binding.channel {
        object.insert("channel".into(), Value::String(channel.to_string()));
    }
    Value::Object(object)
}

fn texture_binding_from_json(value: &Value) -> Result<TextureBinding, Error> {
    let object = expect_object(value, "styling.bindings.entry")?;
    let texture = object
        .get("texture")
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| Error::invalid_input("styling: a texture binding needs a texture index"))?;
    let wrap_u = match object.get("wrapU") {
        Some(Value::String(name)) => WrapMode::parse(name)?,
        Some(_) => return Err(Error::invalid_input("styling: wrapU must be a string")),
        None => WrapMode::Repeat,
    };
    let wrap_v = match object.get("wrapV") {
        Some(Value::String(name)) => WrapMode::parse(name)?,
        Some(_) => return Err(Error::invalid_input("styling: wrapV must be a string")),
        None => WrapMode::Repeat,
    };
    let filter = match object.get("filter") {
        Some(Value::String(name)) => FilterMode::parse(name)?,
        Some(_) => return Err(Error::invalid_input("styling: filter must be a string")),
        None => FilterMode::Linear,
    };
    let channel = match object.get("channel") {
        Some(Value::String(name)) => {
            let mut chars = name.chars();
            let channel = chars.next();
            match (channel, chars.next()) {
                (Some(value @ ('r' | 'g' | 'b' | 'a')), None) => Some(value),
                _ => return Err(Error::invalid_input(format!("styling: channel must be r, g, b or a, got `{name}`"))),
            }
        }
        Some(_) => return Err(Error::invalid_input("styling: channel must be a string")),
        None => None,
    };
    Ok(TextureBinding { texture, wrap_u, wrap_v, filter, channel })
}

fn outline_style_to_json(style: &OutlineStyle) -> Value {
    let mut object = Map::new();
    object.insert("enabled".into(), Value::Bool(style.enabled));
    object.insert("color".into(), bytes_array(style.color));
    object.insert("width".into(), json!(style.width));
    object.insert("distanceScale".into(), json!(style.distance_scale));
    object.insert("referenceDistance".into(), json!(style.reference_distance));
    object.insert("seams".into(), Value::String(style.seams.name().to_owned()));
    object.insert("showSilhouette".into(), Value::Bool(style.show_silhouette));
    object.insert("showObject".into(), Value::Bool(style.show_object));
    object.insert("showMaterial".into(), Value::Bool(style.show_material));
    object.insert("showGroup".into(), Value::Bool(style.show_group));
    object.insert("showOccluder".into(), Value::Bool(style.show_occluder));
    object.insert("aa".into(), Value::Bool(style.aa));
    if let Some(min_depth) = style.min_depth {
        object.insert("minDepth".into(), json!(min_depth));
    }
    if let Some(max_depth) = style.max_depth {
        object.insert("maxDepth".into(), json!(max_depth));
    }
    Value::Object(object)
}

fn outline_style_from_json(value: &Value) -> Result<OutlineStyle, Error> {
    let object = expect_object(value, "styling.outline")?;
    let defaults = OutlineStyle::default();
    Ok(OutlineStyle {
        enabled: match object.get("enabled") {
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(Error::invalid_input("styling: outline enabled must be a boolean")),
            None => defaults.enabled,
        },
        color: match object.get("color") {
            Some(value) if !value.is_null() => color_bytes(value, "outline color")?,
            _ => defaults.color,
        },
        width: optional_number(object, "width", defaults.width, "outline width")?,
        distance_scale: optional_number(object, "distanceScale", defaults.distance_scale, "outline distanceScale")?,
        reference_distance: optional_number(object, "referenceDistance", defaults.reference_distance, "outline referenceDistance")?,
        seams: match object.get("seams") {
            Some(Value::String(name)) => OutlineSeams::parse(name)?,
            Some(_) => return Err(Error::invalid_input("styling: outline seams must be a string")),
            None => defaults.seams,
        },
        show_silhouette: bool_or(object, "showSilhouette", defaults.show_silhouette)?,
        show_object: bool_or(object, "showObject", defaults.show_object)?,
        show_material: bool_or(object, "showMaterial", defaults.show_material)?,
        show_group: bool_or(object, "showGroup", defaults.show_group)?,
        show_occluder: bool_or(object, "showOccluder", defaults.show_occluder)?,
        aa: bool_or(object, "aa", defaults.aa)?,
        min_depth: match object.get("minDepth") {
            Some(value) if !value.is_null() => Some(number(value, "outline minDepth")?),
            _ => None,
        },
        max_depth: match object.get("maxDepth") {
            Some(value) if !value.is_null() => Some(number(value, "outline maxDepth")?),
            _ => None,
        },
    })
}

fn outline_patch_to_json(patch: &OutlinePatch) -> Value {
    let mut object = Map::new();
    if let Some(value) = patch.enabled {
        object.insert("enabled".into(), Value::Bool(value));
    }
    if let Some(value) = patch.color {
        object.insert("color".into(), bytes_array(value));
    }
    if let Some(value) = patch.width {
        object.insert("width".into(), json!(value));
    }
    if let Some(value) = patch.distance_scale {
        object.insert("distanceScale".into(), json!(value));
    }
    if let Some(value) = patch.reference_distance {
        object.insert("referenceDistance".into(), json!(value));
    }
    if let Some(value) = patch.seams {
        object.insert("seams".into(), Value::String(value.name().to_owned()));
    }
    if let Some(value) = patch.show_silhouette {
        object.insert("showSilhouette".into(), Value::Bool(value));
    }
    if let Some(value) = patch.show_object {
        object.insert("showObject".into(), Value::Bool(value));
    }
    if let Some(value) = patch.show_material {
        object.insert("showMaterial".into(), Value::Bool(value));
    }
    if let Some(value) = patch.show_group {
        object.insert("showGroup".into(), Value::Bool(value));
    }
    if let Some(value) = patch.show_occluder {
        object.insert("showOccluder".into(), Value::Bool(value));
    }
    if let Some(value) = patch.aa {
        object.insert("aa".into(), Value::Bool(value));
    }
    if let Some(value) = patch.min_depth {
        match value {
            Some(depth) => object.insert("minDepth".into(), json!(depth)),
            None => object.insert("minDepth".into(), Value::Null),
        };
    }
    if let Some(value) = patch.max_depth {
        match value {
            Some(depth) => object.insert("maxDepth".into(), json!(depth)),
            None => object.insert("maxDepth".into(), Value::Null),
        };
    }
    Value::Object(object)
}

fn outline_patch_from_json(value: &Value) -> Result<OutlinePatch, Error> {
    if value.is_null() {
        return Ok(OutlinePatch::default());
    }
    let object = expect_object(value, "styling outline override")?;
    let optional_opt_number = |key: &str, what: &str| -> Result<Option<Option<f32>>, Error> {
        Ok(match object.get(key) {
            None => None,
            Some(Value::Null) => Some(None),
            Some(value) => Some(Some(number(value, what)?)),
        })
    };
    let optional_bool = |key: &str| -> Result<Option<bool>, Error> {
        Ok(match object.get(key) {
            None => None,
            Some(Value::Null) => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => return Err(Error::invalid_input(format!("styling: {key} must be a boolean"))),
        })
    };
    Ok(OutlinePatch {
        enabled: match object.get("enabled") {
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => return Err(Error::invalid_input("styling: outline enabled must be a boolean")),
            None => None,
        },
        color: match object.get("color") {
            Some(value) if !value.is_null() => Some(color_bytes(value, "outline color")?),
            _ => None,
        },
        width: match object.get("width") {
            Some(value) if !value.is_null() => Some(number(value, "outline width")?),
            _ => None,
        },
        distance_scale: match object.get("distanceScale") {
            Some(value) if !value.is_null() => Some(number(value, "outline distanceScale")?),
            _ => None,
        },
        reference_distance: match object.get("referenceDistance") {
            Some(value) if !value.is_null() => Some(number(value, "outline referenceDistance")?),
            _ => None,
        },
        seams: match object.get("seams") {
            Some(Value::String(name)) => Some(OutlineSeams::parse(name)?),
            Some(Value::Null) | None => None,
            Some(_) => return Err(Error::invalid_input("styling: outline seams must be a string")),
        },
        show_silhouette: optional_bool("showSilhouette")?,
        show_object: optional_bool("showObject")?,
        show_material: optional_bool("showMaterial")?,
        show_group: optional_bool("showGroup")?,
        show_occluder: optional_bool("showOccluder")?,
        aa: optional_bool("aa")?,
        min_depth: optional_opt_number("minDepth", "outline minDepth")?,
        max_depth: optional_opt_number("maxDepth", "outline maxDepth")?,
    })
}

fn definition_normals_to_json(normals: &DefinitionNormals) -> Value {
    let mut object = Map::new();
    if !normals.corners.is_empty() {
        let corners = normals
            .corners
            .iter()
            .map(|((face, corner), normal)| {
                let mut entry = Map::new();
                entry.insert("face".into(), Value::from(*face));
                entry.insert("corner".into(), Value::from(*corner));
                entry.insert("normal".into(), float_array(*normal));
                Value::Object(entry)
            })
            .collect();
        object.insert("corners".into(), Value::Array(corners));
    }
    if !normals.vertices.is_empty() {
        let vertices = normals
            .vertices
            .iter()
            .map(|(vertex, normal)| {
                let mut entry = Map::new();
                entry.insert("vertex".into(), Value::from(*vertex));
                entry.insert("normal".into(), float_array(*normal));
                Value::Object(entry)
            })
            .collect();
        object.insert("vertices".into(), Value::Array(vertices));
    }
    Value::Object(object)
}

fn definition_normals_from_json(value: &Value) -> Result<DefinitionNormals, Error> {
    let object = expect_object(value, "styling.normals.definition")?;
    let mut normals = DefinitionNormals::default();
    if let Some(corners) = object.get("corners") {
        let array = corners.as_array().ok_or_else(|| Error::invalid_input("styling: normals.corners must be an array"))?;
        for entry in array {
            let fields = expect_object(entry, "styling.normals.corner")?;
            let face = fields.get("face").and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).ok_or_else(|| {
                Error::invalid_input("styling: a corner normal needs a face id")
            })?;
            let corner = fields.get("corner").and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).ok_or_else(|| {
                Error::invalid_input("styling: a corner normal needs a corner index")
            })?;
            let normal = normalize_normal(numbers::<3>(fields.get("normal").unwrap_or(&Value::Null), "corner normal")?)?;
            normals.corners.insert((face, corner), normal);
        }
    }
    if let Some(vertices) = object.get("vertices") {
        let array = vertices.as_array().ok_or_else(|| Error::invalid_input("styling: normals.vertices must be an array"))?;
        for entry in array {
            let fields = expect_object(entry, "styling.normals.vertex")?;
            let vertex = fields.get("vertex").and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok()).ok_or_else(|| {
                Error::invalid_input("styling: a vertex normal needs a vertex id")
            })?;
            let normal = normalize_normal(numbers::<3>(fields.get("normal").unwrap_or(&Value::Null), "vertex normal")?)?;
            normals.vertices.insert(vertex, normal);
        }
    }
    Ok(normals)
}

/// Normalises a finite non-zero normal, refusing degenerate input.
pub fn normalize_normal(normal: [f32; 3]) -> Result<[f32; 3], Error> {
    if !normal.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input("styling: a normal must be finite"));
    }
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if length <= 1e-6 {
        return Err(Error::invalid_input("styling: a normal must not be the zero vector"));
    }
    Ok([normal[0] / length, normal[1] / length, normal[2] / length])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shade_classes_have_distinct_ramps_and_validate() {
        let classes = [ShadingClass::Classic, ShadingClass::Skin, ShadingClass::Hair, ShadingClass::Cloth, ShadingClass::Metal, ShadingClass::Eye];
        for left in classes {
            let style = MaterialStyle::of(left);
            style.validate().expect("class defaults validate");
            assert_eq!(ShadingClass::parse(left.name()).expect("parse"), left);
            for right in classes {
                if left != right {
                    assert_ne!(MaterialStyle::of(right), style, "{} and {} differ", left.name(), right.name());
                }
            }
        }
    }

    #[test]
    fn a_material_patch_merges_and_rejects_invalid_values() {
        let mut patch = MaterialStylePatch { class: Some(ShadingClass::Skin), ..MaterialStylePatch::default() };
        let style = patch.apply(None).expect("skin");
        assert_eq!(style.class, ShadingClass::Skin);
        patch.rim_strength = Some(0.75);
        let updated = patch.apply(Some(&style)).expect("merged");
        assert_eq!(updated.rim_strength, 0.75);
        assert_eq!(updated.shadow_tint, style.shadow_tint, "absent members keep their value");
        let bad = MaterialStylePatch { bands: Some(vec![0.5, 0.4]), ..MaterialStylePatch::default() };
        assert!(bad.apply(None).is_err(), "thresholds must ascend");
        let zero = MaterialStylePatch { specular_power: Some(0.0), ..MaterialStylePatch::default() };
        assert!(zero.apply(None).is_err());
    }

    #[test]
    fn styling_round_trips_through_json() {
        let mut styling = Styling::default();
        styling.apply_material_style(1, &MaterialStylePatch { class: Some(ShadingClass::Metal), rim_strength: Some(0.6), ..MaterialStylePatch::default() }).expect("style");
        styling
            .apply_texture_binding(1, TextureUsageStyle::Mask, Some(2), &TextureBindingPatch { wrap_u: Some(WrapMode::Clamp), filter: Some(FilterMode::Nearest), channel: Some('g'), ..TextureBindingPatch::default() })
            .expect("binding");
        styling
            .apply_outline(&OutlinePatch { width: Some(2.5), color: Some([1, 2, 3]), seams: Some(OutlineSeams::Groups), ..OutlinePatch::default() })
            .expect("outline");
        styling.apply_material_outline(1, Some(&OutlinePatch { enabled: Some(false), ..OutlinePatch::default() })).expect("material outline");
        styling
            .apply_group_outline(0, "hair", Some(&OutlinePatch { color: Some([9, 8, 7]), ..OutlinePatch::default() }))
            .expect("group outline");
        styling.normals.insert(
            0,
            DefinitionNormals {
                corners: BTreeMap::from([((0, 1), normalize_normal([0.0, 0.0, 2.0]).expect("unit"))]),
                vertices: BTreeMap::from([(3, normalize_normal([1.0, 0.0, 0.0]).expect("unit"))]),
            },
        );
        assert!(!styling.is_empty());
        let value = styling.to_json_value();
        let decoded = Styling::from_json_value(&value).expect("decode");
        assert_eq!(decoded, styling);
        let text = styling.to_json_text().expect("text");
        let again = Styling::from_json_value(&serde_json::from_str::<Value>(&text).expect("parse")).expect("decode text");
        assert_eq!(again, styling);
    }

    #[test]
    fn an_empty_styling_encodes_an_empty_object() {
        assert!(Styling::default().is_empty());
        assert_eq!(Styling::default().to_json_value(), Value::Object(Map::new()));
    }
}
