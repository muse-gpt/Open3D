//! Wardrobe capability rules: three-state compatibility, combinations,
//! layered envelopes, variants and one-step rollback over capability lists.
//!
//! Nothing here branches on a character name. Every item speaks capabilities,
//! occupied regions, physical blocking regions, evidence actions and optional
//! layer thickness; one evaluator answers whether a combination is verified,
//! pending verification or incompatible, and an apply step only publishes a
//! whole accepted state with one undo step.

use std::collections::{BTreeMap, BTreeSet};

use media_mesh::{MeshDocument, ModelInstanceRecord, ModelParamValue};
use media_types::Error;

/// Compatibility status of one item or a whole outfit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WearStatus {
    /// Interface, versions, ranges and required combined actions all have evidence.
    Verified,
    /// Semantics hold but a combination evidence record is still missing.
    Pending,
    /// A capability, range, lock or physical rule refuses the combination.
    Incompatible,
}

impl WearStatus {
    /// Canonical status name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Pending => "pending",
            Self::Incompatible => "incompatible",
        }
    }

    fn weak(self, other: Self) -> Self {
        let rank = |status: Self| match status {
            Self::Verified => 0,
            Self::Pending => 1,
            Self::Incompatible => 2,
        };
        if rank(self) >= rank(other) { self } else { other }
    }
}

/// One capability identifier and interface version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Capability {
    /// Capability name, for example `shoulder` or `head.under-hat`.
    pub id: String,
    /// Interface version this item requires or provides.
    pub version: u32,
}

impl Capability {
    /// Builds a capability declaration.
    #[must_use]
    pub fn new(id: &str, version: u32) -> Self {
        Self { id: id.to_owned(), version }
    }
}

/// Layer fit inputs for one garment on one body region.
#[derive(Debug, Clone, PartialEq)]
pub struct FitSpec {
    /// Body region whose envelope this layer follows.
    pub region: String,
    /// Inner-to-outer order; lower numbers sit closer to the body.
    pub order: u32,
    /// Gap to the next inner envelope, in millimetres.
    pub inner_gap_mm: f32,
    /// Garment thickness, in millimetres.
    pub thickness_mm: f32,
    /// Optional valid range for the inner gap value seen by this item.
    pub inner_range_mm: Option<(f32, f32)>,
}

/// One evidence record: item revisions together with covered actions and regions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    /// Item ids in the tested combination.
    pub items: Vec<String>,
    /// Item revisions keyed by item id.
    pub revisions: BTreeMap<String, String>,
    /// Actions this evidence covers, for example `turn-head`.
    pub actions: Vec<String>,
    /// Regions this evidence covers, for example `nape`.
    pub regions: Vec<String>,
}

/// Interaction rule naming regions and actions that need combined evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionRule {
    /// First item id.
    pub a: String,
    /// Second item id.
    pub b: String,
    /// Regions where the two interact.
    pub regions: Vec<String>,
    /// Actions that must be exercised together.
    pub actions: Vec<String>,
}

/// One garment in the catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct Garment {
    /// Stable asset id.
    pub id: String,
    /// Content revision of this source.
    pub revision: String,
    /// Capabilities this garment requires from the body or other worn items.
    pub requires: Vec<Capability>,
    /// Capabilities this garment provides to other worn items.
    pub provides: Vec<Capability>,
    /// Occupancy regions; two garments sharing one region conflict.
    pub occupies: Vec<String>,
    /// Regions this garment physically blocks.
    pub blocks: Vec<String>,
    /// Regions that must stay free for this garment to work.
    pub needs_free: Vec<String>,
    /// Regions this garment can hide when it is worn.
    pub covers: Vec<String>,
    /// Optional placed part path relative to the character instance; defaults to the garment id.
    pub part: Option<String>,
    /// Optional variant selection; this item replaces `variant_of` while worn.
    pub variant_of: Option<String>,
    /// Optional garment ids whose presence is required for this variant to apply.
    pub variant_requires: Vec<String>,
    /// Replacement alternatives the author can choose.
    pub alternatives: Vec<String>,
    /// Optional layer thickness on a body region.
    pub fit: Option<FitSpec>,
    /// Whether the item carries controlled regions from the body.
    pub deform_regions: Vec<String>,
}

impl Garment {
    /// A minimal garment declaration.
    #[must_use]
    pub fn new(id: &str, revision: &str) -> Self {
        Self {
            id: id.to_owned(),
            revision: revision.to_owned(),
            requires: Vec::new(),
            provides: Vec::new(),
            occupies: Vec::new(),
            blocks: Vec::new(),
            needs_free: Vec::new(),
            covers: Vec::new(),
            part: None,
            variant_of: None,
            variant_requires: Vec::new(),
            alternatives: Vec::new(),
            fit: None,
            deform_regions: Vec::new(),
        }
    }
}

/// Catalog shared by one family of bodies and garments.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// Capabilities the body provides.
    pub body_capabilities: Vec<Capability>,
    /// Body base envelope radius per region, in millimetres.
    pub body_radius_mm: BTreeMap<String, f32>,
    /// Garments keyed by id.
    pub garments: BTreeMap<String, Garment>,
    /// Combined evidence records.
    pub evidence: Vec<Evidence>,
    /// Interaction rules that require combined evidence when both items are worn.
    pub interactions: Vec<InteractionRule>,
}

/// One worn outfit selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outfit {
    /// Worn garment ids.
    pub worn: BTreeSet<String>,
    /// Chosen variant per base garment id, scoped to this outfit only.
    pub variants: BTreeMap<String, String>,
    /// Locked garment ids; automatic replacement never removes them.
    pub locked: BTreeSet<String>,
}

/// One structured diagnostic about an outfit.
#[derive(Debug, Clone, PartialEq)]
pub struct WardrobeDiagnostic {
    /// Status this diagnostic contributes.
    pub status: WearStatus,
    /// Stable diagnostic code.
    pub code: String,
    /// Related item ids, sorted.
    pub items: Vec<String>,
    /// Region involved, when one exists.
    pub region: Option<String>,
    /// Capability id involved, when one exists.
    pub capability: Option<String>,
    /// Required capability version, when one exists.
    pub version: Option<u32>,
    /// Required actions still lacking evidence.
    pub actions: Vec<String>,
    /// Valid inner range, when a fit range failed.
    pub range_mm: Option<(f32, f32)>,
    /// Observed inner envelope, when a fit range failed.
    pub actual_mm: Option<f32>,
    /// Alternatives the author may choose.
    pub alternatives: Vec<String>,
    /// Locked items preventing replacement.
    pub locked_by: Vec<String>,
    /// Human-readable detail.
    pub message: String,
}

/// Result of evaluating one outfit.
#[derive(Debug, Clone, PartialEq)]
pub struct OutfitReport {
    /// Weakest status across every item and combination.
    pub status: WearStatus,
    /// Active garments after variant resolution.
    pub active: Vec<String>,
    /// Structured diagnostics in stable order.
    pub diagnostics: Vec<WardrobeDiagnostic>,
    /// Derived outer envelope per region, in millimetres.
    pub envelopes_mm: BTreeMap<String, f32>,
    /// Regions hidden by the current outer layers.
    pub hidden_regions: Vec<String>,
    /// Items left visible by the current wear set.
    pub covered_regions: Vec<String>,
}

/// Outcome of one atomic outfit change.
#[derive(Debug, Clone, PartialEq)]
pub struct OutfitCommit {
    /// Whether the new state was published.
    pub accepted: bool,
    /// Status of the evaluated target state.
    pub status: WearStatus,
    /// Undo steps this accepted change consumes: one, or zero on refusal.
    pub undo_steps: u8,
    /// Diagnostics of the evaluated target state.
    pub diagnostics: Vec<WardrobeDiagnostic>,
    /// The published state, or the original state when refused.
    pub outfit: Outfit,
    /// Report of the accepted or evaluated target state.
    pub report: OutfitReport,
}

impl Catalog {
    /// Registers a garment.
    pub fn add(&mut self, garment: Garment) -> &mut Self {
        self.garments.insert(garment.id.clone(), garment);
        self
    }
}

fn revision_matches(catalog: &Catalog, evidence: &Evidence, items: &[String]) -> bool {
    items.iter().all(|id| {
        let expected = catalog.garments.get(id).map(|garment| garment.revision.as_str());
        evidence.revisions.get(id).map(String::as_str) == expected
    }) && evidence.items.len() == items.len()
        && items.iter().all(|id| evidence.items.contains(id))
}

fn resolve_active(outfit: &Outfit, catalog: &Catalog) -> Vec<String> {
    let mut active = Vec::new();
    for id in &outfit.worn {
        if let Some(variant) = outfit.variants.get(id)
            && let Some(garment) = catalog.garments.get(variant)
            && garment.variant_of.as_deref() == Some(id.as_str())
            && garment.variant_requires.iter().all(|required| outfit.worn.contains(required))
        {
            active.push(variant.clone());
            continue;
        }
        active.push(id.clone());
    }
    active.sort();
    active
}

/// Evaluates one outfit against a capability catalog.
///
/// # Errors
/// An outfit naming a garment missing from the catalog is refused.
pub fn evaluate_outfit(outfit: &Outfit, catalog: &Catalog) -> Result<OutfitReport, Error> {
    for id in &outfit.worn {
        if !catalog.garments.contains_key(id) {
            return Err(Error::invalid_input(format!("garment `{id}` is not in the catalog")));
        }
    }
    for (base, variant) in &outfit.variants {
        let Some(garment) = catalog.garments.get(variant) else {
            return Err(Error::invalid_input(format!(
                "garment variant `{variant}` for `{base}` is not in the catalog"
            ))
            .with_context("garment", variant.clone())
            .with_context("base", base.clone()));
        };
        if garment.variant_of.as_deref() != Some(base.as_str()) {
            return Err(Error::invalid_input(format!(
                "garment variant `{variant}` does not belong to base garment `{base}`"
            ))
            .with_context("garment", variant.clone())
            .with_context("base", base.clone()));
        }
    }
    let active = resolve_active(outfit, catalog);
    let mut diagnostics = Vec::new();
    let mut status = WearStatus::Verified;

    // Capability requirements see the body plus every other active garment.
    for id in &active {
        let garment = &catalog.garments[id];
        for requirement in &garment.requires {
            let provided = catalog.body_capabilities.contains(requirement)
                || active.iter().any(|other| {
                    other != id
                        && catalog.garments[other]
                            .provides
                            .iter()
                            .any(|capability| capability == requirement)
                });
            if !provided {
                let mut alternatives = garment.alternatives.clone();
                if let Some(base) = &garment.variant_of {
                    alternatives.push(base.clone());
                }
                for other in &active {
                    if other != id {
                        for candidate in &catalog.garments[other].alternatives {
                            if let Some(candidate_garment) = catalog.garments.get(candidate)
                                && candidate_garment.provides.contains(requirement)
                                && !alternatives.contains(candidate)
                            {
                                alternatives.push(candidate.clone());
                            }
                        }
                    }
                }
                status = status.weak(WearStatus::Incompatible);
                diagnostics.push(WardrobeDiagnostic {
                    status: WearStatus::Incompatible,
                    code: "missing-capability".to_owned(),
                    items: vec![id.clone()],
                    region: None,
                    capability: Some(requirement.id.clone()),
                    version: Some(requirement.version),
                    actions: Vec::new(),
                    range_mm: None,
                    actual_mm: None,
                    alternatives,
                    locked_by: Vec::new(),
                    message: format!(
                        "garment `{id}` needs capability `{}` version {}",
                        requirement.id, requirement.version
                    ),
                });
            }
        }
    }

    // Occupancy conflicts and locks.
    for first_index in 0..active.len() {
        for second_index in first_index + 1..active.len() {
            let a = &active[first_index];
            let b = &active[second_index];
            let ga = &catalog.garments[a];
            let gb = &catalog.garments[b];
            for region in ga.occupies.iter().filter(|region| gb.occupies.contains(region)) {
                let locked_by: Vec<String> = [a, b]
                    .into_iter()
                    .filter(|id| outfit.locked.contains(id.as_str()))
                    .map(|id| id.clone())
                    .collect();
                let alternatives: Vec<String> = ga.alternatives.iter().chain(gb.alternatives.iter()).cloned().collect();
                status = status.weak(WearStatus::Incompatible);
                diagnostics.push(WardrobeDiagnostic {
                    status: WearStatus::Incompatible,
                    code: if locked_by.is_empty() { "occupancy-overlap" } else { "locked-occupancy" }.to_owned(),
                    items: vec![a.clone(), b.clone()],
                    region: Some(region.clone()),
                    capability: None,
                    version: None,
                    actions: Vec::new(),
                    range_mm: None,
                    actual_mm: None,
                    alternatives: if locked_by.is_empty() { alternatives } else { Vec::new() },
                    locked_by,
                    message: format!("garments `{a}` and `{b}` both occupy `{region}`"),
                });
            }
            // Physical blocking vs required free region.
            for (blocker, blocked) in [(a, b), (b, a)] {
                let gb_id = blocked;
                let g_blocker = &catalog.garments[blocker];
                let g_blocked = &catalog.garments[gb_id];
                for region in g_blocker.blocks.iter().filter(|region| g_blocked.needs_free.contains(region)) {
                    status = status.weak(WearStatus::Incompatible);
                    diagnostics.push(WardrobeDiagnostic {
                        status: WearStatus::Incompatible,
                        code: "blocked-region".to_owned(),
                        items: vec![blocker.clone(), blocked.clone()],
                        region: Some(region.clone()),
                        capability: None,
                        version: None,
                        actions: Vec::new(),
                        range_mm: None,
                        actual_mm: None,
                        alternatives: g_blocker.alternatives.clone(),
                        locked_by: Vec::new(),
                        message: format!("garment `{blocker}` blocks region `{region}` needed by `{blocked}`"),
                    });
                }
            }
        }
    }

    // Combined-evidence requirements.
    for rule in &catalog.interactions {
        if !active.contains(&rule.a) || !active.contains(&rule.b) {
            continue;
        }
        let pair = {
            let mut pair = vec![rule.a.clone(), rule.b.clone()];
            pair.sort();
            pair
        };
        let covered: BTreeSet<&str> = catalog
            .evidence
            .iter()
            .filter(|evidence| revision_matches(catalog, evidence, &pair))
            .flat_map(|evidence| evidence.actions.iter().map(String::as_str))
            .collect();
        let missing: Vec<String> = rule.actions.iter().filter(|action| !covered.contains(action.as_str())).cloned().collect();
        if !missing.is_empty() {
            status = status.weak(WearStatus::Pending);
            diagnostics.push(WardrobeDiagnostic {
                status: WearStatus::Pending,
                code: "missing-combination-evidence".to_owned(),
                items: pair,
                region: rule.regions.first().cloned(),
                capability: None,
                version: None,
                actions: missing,
                range_mm: None,
                actual_mm: None,
                alternatives: Vec::new(),
                locked_by: Vec::new(),
                message: format!("garments `{}` and `{}` need combined action evidence", rule.a, rule.b),
            });
        }
    }

    // Layered envelopes from the body outward, per region.
    let mut envelopes = catalog.body_radius_mm.clone();
    let mut by_region: BTreeMap<&str, Vec<(&str, &FitSpec)>> = BTreeMap::new();
    for id in &active {
        if let Some(fit) = &catalog.garments[id].fit {
            by_region.entry(fit.region.as_str()).or_default().push((id.as_str(), fit));
        }
    }
    for (region, layers) in &mut by_region {
        layers.sort_by_key(|(_, fit)| fit.order);
        let mut outer = envelopes.get(*region).copied().unwrap_or(0.0);
        for (id, fit) in layers.iter() {
            let inner = outer + fit.inner_gap_mm;
            if let Some((min, max)) = fit.inner_range_mm
                && (inner < min || inner > max)
            {
                status = status.weak(WearStatus::Incompatible);
                diagnostics.push(WardrobeDiagnostic {
                    status: WearStatus::Incompatible,
                    code: "fit-range".to_owned(),
                    items: vec![(*id).to_owned()],
                    region: Some((*region).to_owned()),
                    capability: None,
                    version: None,
                    actions: Vec::new(),
                    range_mm: Some((min, max)),
                    actual_mm: Some(inner),
                    alternatives: catalog.garments[*id].alternatives.clone(),
                    locked_by: Vec::new(),
                    message: format!(
                        "garment `{id}` needs inner envelope in [{min}, {max}] mm on `{region}`, observed {inner} mm"
                    ),
                });
            }
            outer = inner + fit.thickness_mm;
        }
        envelopes.insert((*region).to_owned(), outer);
    }

    // Coverage and hiding are derived from the actual wear set.
    let covered: BTreeSet<String> = active
        .iter()
        .flat_map(|id| catalog.garments[id].covers.iter().cloned())
        .collect();
    let mut covered_regions: Vec<String> = covered.into_iter().collect();
    covered_regions.sort();
    let hidden_regions = covered_regions.clone();

    diagnostics.sort_by(|a, b| (&a.code, &a.items, &a.region).cmp(&(&b.code, &b.items, &b.region)));
    let active_ordered = active;
    Ok(OutfitReport {
        status,
        active: active_ordered,
        diagnostics,
        envelopes_mm: envelopes,
        hidden_regions,
        covered_regions,
    })
}

/// Applies one outfit change atomically.
///
/// Incompatible target states are refused whole and publish nothing; accepted
/// changes consume one undo step. A pending state may be saved as a draft but
/// keeps its pending status and is never reported as verified.
///
/// # Errors
/// An outfit naming a garment missing from the catalog is refused.
pub fn apply_outfit(
    current: &Outfit,
    catalog: &Catalog,
    change: impl FnOnce(&mut Outfit),
) -> Result<OutfitCommit, Error> {
    let mut target = current.clone();
    change(&mut target);
    let report = evaluate_outfit(&target, catalog)?;
    if report.status == WearStatus::Incompatible {
        let original = evaluate_outfit(current, catalog)?;
        return Ok(OutfitCommit {
            accepted: false,
            status: report.status,
            undo_steps: 0,
            diagnostics: report.diagnostics.clone(),
            outfit: current.clone(),
            report: original,
        });
    }
    let changed = *current != target;
    Ok(OutfitCommit {
        accepted: true,
        status: report.status,
        undo_steps: u8::from(changed),
        diagnostics: report.diagnostics.clone(),
        outfit: target,
        report,
    })
}

/// One outfit change patch in host spelling, applied by the project planner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutfitChange {
    /// Garments to wear.
    pub wear: Vec<String>,
    /// Garments to remove.
    pub unwear: Vec<String>,
    /// Variant selections keyed by base garment.
    pub variants: Vec<(String, String)>,
    /// Variants to clear.
    pub clear_variants: Vec<String>,
    /// Garments to lock.
    pub lock: Vec<String>,
    /// Garments to unlock.
    pub unlock: Vec<String>,
}

/// One reserved outfit parameter to persist on the target model record.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectOutfitParam {
    /// Reserved parameter name.
    pub name: String,
    /// Numeric value when present.
    pub number: Option<f32>,
    /// Text value when present.
    pub text: Option<String>,
}

/// One object visibility change produced by a wardrobe commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectVisibility {
    /// Placement id to show or hide.
    pub object: u32,
    /// Desired visibility.
    pub visible: bool,
}

/// Project-bound wardrobe preview and commit plan.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectOutfitPlan {
    /// Target character model instance path.
    pub target: String,
    /// Whether the outfit state was accepted.
    pub accepted: bool,
    /// Compatibility status of the evaluated target.
    pub status: WearStatus,
    /// Whether a project transaction would change any state.
    pub changed: bool,
    /// Diagnostics of the evaluated target state.
    pub diagnostics: Vec<WardrobeDiagnostic>,
    /// Outfit read from the project before this change.
    pub previous: Outfit,
    /// Published outfit when accepted, or the current outfit when refused.
    pub outfit: Outfit,
    /// Report of the accepted or evaluated target state.
    pub report: OutfitReport,
    /// Reserved outfit parameters to write on the target record.
    pub params: Vec<ProjectOutfitParam>,
    /// Visibility changes for garment part objects.
    pub visibility: Vec<ProjectVisibility>,
}

const OUTFIT_PREFIX: &str = "$o3d/outfit.";

fn garment_part_path(target: &str, garment: &Garment) -> String {
    let raw = garment.part.as_deref().unwrap_or(&garment.id);
    if raw.starts_with(target) && raw.as_bytes().get(target.len()) == Some(&b'/') {
        raw.to_owned()
    }
    else {
        format!("{target}/{raw}")
    }
}

fn outfit_part_visible(document: &MeshDocument, record: &ModelInstanceRecord) -> bool {
    record.objects.iter().any(|id| {
        document
            .objects()
            .iter()
            .any(|object| object.id.0 == *id && object.visible)
    })
}

fn decode_outfit_record(record: &ModelInstanceRecord) -> Outfit {
    let mut outfit = Outfit::default();
    for (name, value) in &record.params {
        let Some(tail) = name.strip_prefix(OUTFIT_PREFIX) else {
            continue;
        };
        if let Some(id) = tail.strip_prefix("worn.")
            && matches!(value, ModelParamValue::Number(number) if *number != 0.0)
        {
            outfit.worn.insert(id.to_owned());
        }
        else if let Some(base) = tail.strip_prefix("variant.")
            && let ModelParamValue::Text(variant) = value
        {
            outfit.variants.insert(base.to_owned(), variant.clone());
        }
        else if let Some(id) = tail.strip_prefix("locked.")
            && matches!(value, ModelParamValue::Number(number) if *number != 0.0)
        {
            outfit.locked.insert(id.to_owned());
        }
    }
    outfit
}

fn infer_visible_outfit(document: &MeshDocument, target: &str, catalog: &Catalog) -> Outfit {
    let records: BTreeMap<&str, &ModelInstanceRecord> =
        document.models().iter().map(|record| (record.path.as_str(), record)).collect();
    let mut outfit = Outfit::default();
    for garment in catalog.garments.values() {
        if garment.variant_of.is_some() {
            continue;
        }
        let Some(record) = records.get(garment_part_path(target, garment).as_str()) else {
            continue;
        };
        if outfit_part_visible(document, record) {
            outfit.worn.insert(garment.id.clone());
        }
    }
    let mut resolved_bases = BTreeSet::new();
    for garment in catalog.garments.values() {
        let Some(base) = garment.variant_of.as_deref() else {
            continue;
        };
        let Some(record) = records.get(garment_part_path(target, garment).as_str()) else {
            continue;
        };
        if outfit_part_visible(document, record) && resolved_bases.insert(base.to_owned()) {
            outfit.worn.insert(base.to_owned());
            outfit.variants.insert(base.to_owned(), garment.id.clone());
        }
    }
    outfit
}

fn write_outfit_params(outfit: &Outfit, report: &OutfitReport, catalog: &Catalog) -> Vec<ProjectOutfitParam> {
    let mut params = vec![
        ProjectOutfitParam { name: format!("{OUTFIT_PREFIX}version"), number: Some(1.0), text: None },
        ProjectOutfitParam { name: format!("{OUTFIT_PREFIX}status"), number: None, text: Some(report.status.name().to_owned()) },
    ];
    for id in &outfit.worn {
        params.push(ProjectOutfitParam { name: format!("{OUTFIT_PREFIX}worn.{id}"), number: Some(1.0), text: None });
    }
    for (base, variant) in &outfit.variants {
        params.push(ProjectOutfitParam {
            name: format!("{OUTFIT_PREFIX}variant.{base}"),
            number: None,
            text: Some(variant.clone()),
        });
    }
    for id in &outfit.locked {
        params.push(ProjectOutfitParam { name: format!("{OUTFIT_PREFIX}locked.{id}"), number: Some(1.0), text: None });
    }
    let mut revisions: BTreeSet<&str> = outfit.worn.iter().map(String::as_str).collect();
    revisions.extend(report.active.iter().map(String::as_str));
    for id in revisions {
        if let Some(garment) = catalog.garments.get(id) {
            params.push(ProjectOutfitParam {
                name: format!("{OUTFIT_PREFIX}revision.{id}"),
                number: None,
                text: Some(garment.revision.clone()),
            });
        }
    }
    params
}

/// Plans one wardrobe change bound to a character model instance in the project.
///
/// The current outfit is read from the target record's reserved outfit state,
/// or inferred from the visible garment parts when the character has no saved
/// wardrobe state yet. Refused, unchanged and pending states are classified by
/// the same capability rules as the pure evaluator.
///
/// # Errors
/// A missing target, missing catalog source or malformed state is refused whole.
pub fn plan_project_outfit(
    document: &MeshDocument,
    target: &str,
    catalog: &Catalog,
    change: &OutfitChange,
) -> Result<ProjectOutfitPlan, Error> {
    let record = document
        .models()
        .iter()
        .find(|record| record.path == target)
        .ok_or_else(|| {
            Error::invalid_input(format!("wardrobe target `{target}` is not a model instance"))
                .with_context("model", target.to_owned())
        })?;
    let stored = record.params.keys().any(|name| name.starts_with(OUTFIT_PREFIX));
    let current = if stored {
        decode_outfit_record(record)
    }
    else {
        infer_visible_outfit(document, target, catalog)
    };
    let commit = apply_outfit(&current, catalog, |outfit| {
        for item in &change.unwear {
            outfit.worn.remove(item);
        }
        for item in &change.wear {
            outfit.worn.insert(item.clone());
        }
        for (base, variant) in &change.variants {
            outfit.variants.insert(base.clone(), variant.clone());
        }
        for base in &change.clear_variants {
            outfit.variants.remove(base);
        }
        for item in &change.unlock {
            outfit.locked.remove(item);
        }
        for item in &change.lock {
            outfit.locked.insert(item.clone());
        }
    })?;
    let changed = commit.accepted && commit.undo_steps > 0;
    let mut params = Vec::new();
    let mut visibility = Vec::new();
    if changed {
        params = write_outfit_params(&commit.outfit, &commit.report, catalog);
        let active: BTreeSet<&str> = commit.report.active.iter().map(String::as_str).collect();
        let records: BTreeMap<&str, &ModelInstanceRecord> =
            document.models().iter().map(|record| (record.path.as_str(), record)).collect();
        let mut desired: BTreeMap<u32, bool> = BTreeMap::new();
        for garment in catalog.garments.values() {
            let path = garment_part_path(target, garment);
            let Some(part) = records.get(path.as_str()) else {
                continue;
            };
            let visible = active.contains(garment.id.as_str());
            for object in &part.objects {
                desired.insert(*object, visible);
            }
        }
        for (object, visible) in desired {
            let current_visible = document
                .objects()
                .iter()
                .find(|entry| entry.id.0 == object)
                .map_or(true, |entry| entry.visible);
            if current_visible != visible {
                visibility.push(ProjectVisibility { object, visible });
            }
        }
    }
    Ok(ProjectOutfitPlan {
        target: target.to_owned(),
        accepted: commit.accepted,
        status: commit.status,
        changed,
        diagnostics: commit.diagnostics,
        previous: current,
        outfit: commit.outfit,
        report: commit.report,
        params,
        visibility,
    })
}
