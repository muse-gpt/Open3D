//! The cross-domain command batch over the three command domains.
//!
//! [`apply_commands`] runs a typed command batch against a private copy of the
//! document and returns the new document only when the whole batch succeeded,
//! so a rejected command can never leave a half-edited model behind. Each
//! command names its domain once, at the boundary this crate owns.

use media_mesh::MeshDocument;
use media_types::Error;
use open3d_document::change::{ChangeReport, StylingChange};
use open3d_document::construction::Construction;
use open3d_document::style::Styling;
use open3d_document::{decode_styled, encode_styled_full_with};

/// Runs one typed command against the caller's working document copy and styling.
pub(crate) fn execute(
    document: &mut MeshDocument,
    styling: &mut Styling,
    construction: &mut Construction,
    command: &Command,
) -> Result<CommandResult, Error> {
    match command {
        Command::Modeling(inner) => open3d_modeling::doc::run_modeling_extended(document, styling, construction, inner)
            .map(CommandResult::Modeling),
        Command::Animation(inner) => open3d_animation::doc::run_animation(document, inner).map(CommandResult::Animation),
        Command::Audio(inner) => open3d_audio::run_audio(document, inner).map(CommandResult::Audio),
    }
}

/// One authoring command in native Rust types, tagged by its domain.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A mesh, material, texture or instance command.
    Modeling(open3d_modeling::command::ModelingCommand),
    /// A skeleton or stored-clip command.
    Animation(open3d_animation::command::AnimationCommand),
    /// A timeline audio command.
    Audio(open3d_audio::command::AudioCommand),
}

/// The typed answer of one command, tagged by its domain.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandResult {
    /// The answer of one modelling command.
    Modeling(open3d_modeling::command::ModelingResult),
    /// The answer of one animation command.
    Animation(open3d_animation::command::AnimationResult),
    /// The answer of one audio command.
    Audio(open3d_audio::command::AudioResult),
}

/// Outcome of one accepted command batch.
#[derive(Debug, Clone)]
pub struct ApplyResult {
    /// Canonical JSON text of the document after the batch.
    pub document: String,
    /// One typed answer per command, in command order.
    pub results: Vec<CommandResult>,
    /// Revision the new document was saved at.
    pub revision: u32,
    /// Everything the batch changed relative to the input document.
    pub changes: media_mesh::ChangeSet,
    /// Styling and identity scope of the same batch.
    pub styling: StylingChange,
    /// Whether neutral definition/use identities changed.
    pub semantics: bool,
}

/// Runs a typed batch of commands and returns the new text, answers, revision and change set.
///
/// A document or a previous result may be passed as the input: only the
/// `document` member of a result is read, so a host can feed the whole answer
/// of one call into the next. Any failing command aborts the batch and the
/// caller's text is untouched. `base` is the revision the caller believes it
/// is editing; a mismatch is refused as `stale_revision` so an outdated host
/// cannot overwrite work it never saw. `changes` is the full invalidation set
/// between the input document and the accepted result: direct writes, the
/// placements they affect, deletions, topology deltas and document-level data.
///
/// `document` stays canonical text so a host never has to parse and re-stringify
/// the whole model to keep its own copy in sync.
///
/// # Errors
/// A decode failure, a stale base revision, a refused command or a failed
/// validation aborts the whole batch with the command index in the context.
pub fn apply_commands(document: &str, commands: &[Command], base: Option<u32>) -> Result<ApplyResult, Error> {
    let decoded = decode_styled(document)?;
    let mut document = decoded.document;
    let mut styling = decoded.styling;
    let semantics = decoded.semantics;
    let mut construction = decoded.construction;
    let before = StyledBefore {
        document: document.clone(),
        styling: styling.clone(),
        semantics: semantics.clone(),
    };
    document.begin_edit(base)?;
    let mut results = Vec::with_capacity(commands.len());
    for (index, command) in commands.iter().enumerate() {
        let result = execute(&mut document, &mut styling, &mut construction, command)
            .map_err(|error| error.with_context("command", index.to_string()))?;
        results.push(result);
    }
    open3d_modeling::model::validate_models(&document)?;
    document.validate()?;
    let report = ChangeReport::between(&before.document, &before.styling, &before.semantics, &document, &styling, &semantics);
    let revision = document.revision;
    let text = encode_styled_full_with(&document, &styling, &semantics, &construction)?;
    Ok(ApplyResult { document: text, results, revision, changes: report.changes, styling: report.styling, semantics: report.semantics })
}

struct StyledBefore {
    document: MeshDocument,
    styling: Styling,
    semantics: open3d_document::SceneSemantics,
}
