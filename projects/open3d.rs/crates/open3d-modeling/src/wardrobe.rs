//! Wardrobe capability rules: three-state compatibility, combinations,
//! layered envelopes, variants and one-step rollback over capability lists.
//!
//! Nothing here branches on a character name. Every item speaks capabilities,
//! occupied regions, physical blocking regions, evidence actions and optional
//! layer thickness; one evaluator answers whether a combination is verified,
//! pending verification or incompatible, and an apply step only publishes a
//! whole accepted state with one undo step.

use std::collections::{BTreeMap, BTreeSet};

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
