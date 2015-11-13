//! Persistent model assembly: root placements, named ports and rigid
//! attachments stored on the existing model-instance records.
//!
//! The product extension lives in reserved parameter keys carrying no JSON
//! payload: each transform component is its own typed parameter and each
//! relation is a handful of text/number keys. The document codec remains the
//! one Boost schema; these keys round-trip through save and open unchanged.
//! World transforms and world ports are derived on read and never written back.

use std::collections::{BTreeMap, HashMap, HashSet};

use geometry::{Affine3, Quat, Vec3};
use media_mesh::{MeshDocument, ModelInstanceRecord, ModelParamValue, ModelPortRecord};
use media_types::Error;
use open3d_types::Trs;

const ROOT_PREFIX: &str = "$o3d/root.";
const OFFSET_PREFIX: &str = "$o3d/offset.";
const HOST_KEY: &str = "$o3d/host";
const PORT_KEY: &str = "$o3d/port";
const PORT_CAPABILITY_KEY: &str = "$o3d/port.capability";
const PORT_VERSION_KEY: &str = "$o3d/port.version";
const PORT_META_PREFIX: &str = "$o3d/port-meta.";

/// One resolved public port in world space.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedModelPort {
    /// Port name.
    pub name: String,
    /// World position in millimetres.
    pub point: Vec3,
    /// World direction, when declared.
    pub normal: Option<Vec3>,
    /// World up hint, when declared.
    pub up: Option<Vec3>,
    /// World orientation `[x, y, z, w]`, when the port declares one.
    pub rotation: Option<[f32; 4]>,
    /// Capability this port provides; defaults to the port name.
    pub capability: String,
    /// Interface version of the capability; defaults to one.
    pub version: u32,
}

/// One model instance resolved against the current relation graph.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedModel {
    /// Stable instance key.
    pub key: String,
    /// Stable instance path.
    pub path: String,
    /// Model asset key.
    pub definition_key: String,
    /// World translation of the instance root, in millimetres.
    pub translation: Vec3,
    /// World rotation of the instance root as `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// Host instance path when attached.
    pub host: Option<String>,
    /// Host port name when attached.
    pub port: Option<String>,
    /// Capability the port provided at attachment time.
    pub port_capability: Option<String>,
    /// Interface version the attachment was bound to.
    pub port_version: Option<u32>,
    /// World resolved public ports, keyed by name.
    pub ports: BTreeMap<String, ResolvedModelPort>,
}

/// The parsed attachment of one record.
struct Attachment {
    host: String,
    port: String,
    capability: String,
    version: u32,
    offset: Trs,
}

/// Structured view of one persisted record's attachment, for host projections.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelAttachment {
    /// Host instance path.
    pub host: String,
    /// Host port name.
    pub port: String,
    /// Capability the relation is bound to.
    pub capability: String,
    /// Interface version the relation is bound to.
    pub version: u32,
    /// Rigid offset relative to the port.
    pub offset: Trs,
}

/// Reads a record's declared root placement, when present.
///
/// # Errors
/// Malformed reserved keys are refused with the record path.
pub fn record_root(record: &ModelInstanceRecord) -> Result<Option<Trs>, Error> {
    parse_trs(record, ROOT_PREFIX)
}

/// Reads a record's persisted attachment, when present.
///
/// # Errors
/// Malformed reserved keys are refused with the record path.
pub fn record_attachment(record: &ModelInstanceRecord) -> Result<Option<ModelAttachment>, Error> {
    Ok(parse_attachment(record)?.map(|attachment| ModelAttachment {
        host: attachment.host,
        port: attachment.port,
        capability: attachment.capability,
        version: attachment.version,
        offset: attachment.offset,
    }))
}

/// Reads explicit capability and version declarations of one port, when present.
///
/// # Errors
/// Malformed reserved keys are refused with the record path.
pub fn declared_port_meta(record: &ModelInstanceRecord, port: &str) -> Result<Option<(String, u32)>, Error> {
    let capability_key = format!("{PORT_META_PREFIX}{port}.capability");
    let version_key = format!("{PORT_META_PREFIX}{port}.version");
    if !record.params.contains_key(&capability_key) && !record.params.contains_key(&version_key) {
        return Ok(None);
    }
    Ok(Some(port_meta(record, port)?))
}

fn param_number(record: &ModelInstanceRecord, key: &str) -> Result<Option<f32>, Error> {
    match record.params.get(key) {
        None => Ok(None),
        Some(ModelParamValue::Number(value)) if value.is_finite() => Ok(Some(*value)),
        Some(ModelParamValue::Number(_)) => {
            Err(Error::invalid_input(format!("model instance `{}` parameter `{key}` is not finite", record.path)))
        }
        Some(ModelParamValue::Text(_)) => {
            Err(Error::invalid_input(format!("model instance `{}` parameter `{key}` must be a number", record.path)))
        }
    }
}

fn param_text<'a>(record: &'a ModelInstanceRecord, key: &str) -> Result<Option<&'a str>, Error> {
    match record.params.get(key) {
        None => Ok(None),
        Some(ModelParamValue::Text(value)) => Ok(Some(value.as_str())),
        Some(ModelParamValue::Number(_)) => {
            Err(Error::invalid_input(format!("model instance `{}` parameter `{key}` must be text", record.path)))
        }
    }
}

fn parse_trs(record: &ModelInstanceRecord, prefix: &str) -> Result<Option<Trs>, Error> {
    let keys = [
        ("tx", 0.0),
        ("ty", 0.0),
        ("tz", 0.0),
        ("rx", 0.0),
        ("ry", 0.0),
        ("rz", 0.0),
        ("rw", 1.0),
        ("sx", 1.0),
        ("sy", 1.0),
        ("sz", 1.0),
        ("px", 0.0),
        ("py", 0.0),
        ("pz", 0.0),
    ];
    if !keys.iter().any(|(suffix, _)| record.params.contains_key(&format!("{prefix}{suffix}"))) {
        return Ok(None);
    }
    let mut values = [0.0f32; 13];
    for (index, (suffix, default)) in keys.iter().enumerate() {
        values[index] = param_number(record, &format!("{prefix}{suffix}"))?.unwrap_or(*default);
    }
    let trs = Trs {
        translation: [values[0], values[1], values[2]],
        rotation: [values[3], values[4], values[5], values[6]],
        scale: [values[7], values[8], values[9]],
        pivot: [values[10], values[11], values[12]],
    };
    trs.affine()?;
    Ok(Some(trs))
}

fn parse_attachment(record: &ModelInstanceRecord) -> Result<Option<Attachment>, Error> {
    let Some(host) = param_text(record, HOST_KEY)? else {
        return Ok(None);
    };
    let port = param_text(record, PORT_KEY)?
        .ok_or_else(|| Error::invalid_input(format!("model instance `{}` names a host but no port", record.path)))?
        .to_owned();
    let capability = param_text(record, PORT_CAPABILITY_KEY)?.unwrap_or(&port).to_owned();
    let version = match param_number(record, PORT_VERSION_KEY)? {
        Some(value) if value >= 0.0 && value.fract() == 0.0 && value <= f32::from(u16::MAX) => value as u32,
        Some(value) => {
            return Err(Error::invalid_input(format!(
                "model instance `{}` attachment version {value} is not a positive integer",
                record.path
            )));
        }
        None => 1,
    };
    let offset = parse_trs(record, OFFSET_PREFIX)?.unwrap_or_default();
    Ok(Some(Attachment { host: host.to_owned(), port, capability, version, offset }))
}

fn port_meta(record: &ModelInstanceRecord, port: &str) -> Result<(String, u32), Error> {
    let capability_key = format!("{PORT_META_PREFIX}{port}.capability");
    let version_key = format!("{PORT_META_PREFIX}{port}.version");
    let capability = param_text(record, &capability_key)?.unwrap_or(port).to_owned();
    let version = match param_number(record, &version_key)? {
        Some(value) if value >= 0.0 && value.fract() == 0.0 && value <= f32::from(u16::MAX) => value as u32,
        Some(value) => {
            return Err(Error::invalid_input(format!(
                "model instance `{}` port `{port}` version {value} is not a positive integer",
                record.path
            )));
        }
        None => 1,
    };
    Ok((capability, version))
}

/// Encodes a root placement into reserved model-record parameters.
pub fn root_entries(transform: Trs) -> Vec<(String, ModelParamValue)> {
    trs_entries(ROOT_PREFIX, transform)
}

/// Encodes a rigid attachment into reserved model-record parameters.
pub fn attachment_entries(host: &str, port: &str, capability: &str, version: u32, offset: Trs) -> Vec<(String, ModelParamValue)> {
    let mut entries = vec![
        (HOST_KEY.to_owned(), ModelParamValue::Text(host.to_owned())),
        (PORT_KEY.to_owned(), ModelParamValue::Text(port.to_owned())),
        (PORT_CAPABILITY_KEY.to_owned(), ModelParamValue::Text(capability.to_owned())),
        (PORT_VERSION_KEY.to_owned(), ModelParamValue::Number(version as f32)),
    ];
    entries.extend(trs_entries(OFFSET_PREFIX, offset));
    entries
}

/// Encodes one port's capability and interface version.
pub fn port_meta_entries(port: &str, capability: &str, version: u32) -> Vec<(String, ModelParamValue)> {
    vec![
        (format!("{PORT_META_PREFIX}{port}.capability"), ModelParamValue::Text(capability.to_owned())),
        (format!("{PORT_META_PREFIX}{port}.version"), ModelParamValue::Number(version as f32)),
    ]
}

fn trs_entries(prefix: &str, transform: Trs) -> Vec<(String, ModelParamValue)> {
    let numbers = [
        transform.translation[0],
        transform.translation[1],
        transform.translation[2],
        transform.rotation[0],
        transform.rotation[1],
        transform.rotation[2],
        transform.rotation[3],
        transform.scale[0],
        transform.scale[1],
        transform.scale[2],
        transform.pivot[0],
        transform.pivot[1],
        transform.pivot[2],
    ];
    let suffixes = ["tx", "ty", "tz", "rx", "ry", "rz", "rw", "sx", "sy", "sz", "px", "py", "pz"];
    suffixes
        .iter()
        .zip(numbers)
        .map(|(suffix, value)| (format!("{prefix}{suffix}"), ModelParamValue::Number(value)))
        .collect()
}

fn port_affine(port: &ModelPortRecord) -> Result<Affine3, Error> {
    Trs {
        translation: port.point,
        rotation: port.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
        scale: [1.0; 3],
        pivot: [0.0; 3],
    }
    .affine()
}

fn quat_of(frame: &Affine3) -> [f32; 4] {
    match Quat::from_basis(&frame.m) {
        Some(quat) => [quat.x, quat.y, quat.z, quat.w],
        None => [0.0, 0.0, 0.0, 1.0],
    }
}

fn quat_from_array(values: [f32; 4]) -> Quat {
    let [x, y, z, w] = values;
    Quat { w, x, y, z }
}

/// Validates the complete model relation graph before a revision is published.
///
/// Checks missing hosts, self and indirect cycles, missing ports, capability
/// and version mismatches, occupied ports, broken product references and
/// multiple ownership of one placement.
///
/// # Errors
/// `invalid_input` carrying the offending paths, port, capability or version.
pub fn validate_models(document: &MeshDocument) -> Result<(), Error> {
    let records: HashMap<&str, &ModelInstanceRecord> =
        document.models().iter().map(|record| (record.path.as_str(), record)).collect();
    let object_ids: HashSet<u32> = document.objects().iter().map(|object| object.id.0).collect();
    let definition_ids: HashSet<u32> = document.definitions().iter().map(|definition| definition.id.0).collect();
    let mut attachments: HashMap<String, Attachment> = HashMap::new();
    let mut occupied: HashMap<(String, String), String> = HashMap::new();

    for record in document.models() {
        for object in &record.objects {
            if !object_ids.contains(object) {
                return Err(Error::invalid_input(format!(
                    "model instance `{}` references object {} which does not exist",
                    record.path, object
                )));
            }
        }
        for definition in &record.definitions {
            if !definition_ids.contains(definition) {
                return Err(Error::invalid_input(format!(
                    "model instance `{}` references definition {} which does not exist",
                    record.path, definition
                )));
            }
        }
        parse_trs(record, ROOT_PREFIX).map_err(|error| error.with_context("model", record.path.clone()))?;
        let Some(attachment) = parse_attachment(record).map_err(|error| error.with_context("model", record.path.clone()))? else {
            continue;
        };
        if attachment.host == record.path {
            return Err(Error::invalid_input(format!("model instance `{}` cannot attach to itself", record.path))
                .with_context("model", record.path.clone())
                .with_context("host", record.path.clone()));
        }
        let Some(host) = records.get(attachment.host.as_str()) else {
            return Err(Error::invalid_input(format!(
                "model instance `{}` is attached to missing host `{}`",
                record.path, attachment.host
            ))
            .with_context("model", record.path.clone())
            .with_context("host", attachment.host.clone()));
        };
        let Some(port) = host.ports.get(&attachment.port) else {
            return Err(Error::invalid_input(format!(
                "model instance `{}` is attached to missing port `{}` on host `{}`",
                record.path, attachment.port, attachment.host
            ))
            .with_context("model", record.path.clone())
            .with_context("host", attachment.host.clone())
            .with_context("port", attachment.port.clone()));
        };
        let _ = port;
        let (capability, version) = port_meta(host, &attachment.port)?;
        if capability != attachment.capability {
            return Err(Error::invalid_input(format!(
                "port `{}` on host `{}` provides capability `{capability}`, not `{}`",
                attachment.port, attachment.host, attachment.capability
            ))
            .with_context("model", record.path.clone())
            .with_context("host", attachment.host.clone())
            .with_context("port", attachment.port.clone())
            .with_context("capability", attachment.capability.clone())
            .with_context("available", capability));
        }
        if version != attachment.version {
            return Err(Error::invalid_input(format!(
                "port `{}` on host `{}` is version {version}, attachment `{}` requires version {}",
                attachment.port, attachment.host, record.path, attachment.version
            ))
            .with_context("model", record.path.clone())
            .with_context("host", attachment.host.clone())
            .with_context("port", attachment.port.clone())
            .with_context("capability", attachment.capability.clone())
            .with_context("version", attachment.version.to_string())
            .with_context("available", version.to_string()));
        }
        if let Some(existing) = occupied.insert((attachment.host.clone(), attachment.port.clone()), record.path.clone()) {
            return Err(Error::invalid_input(format!(
                "port `{}` on host `{}` already holds model instance `{existing}`",
                attachment.port, attachment.host
            ))
            .with_context("model", record.path.clone())
            .with_context("host", attachment.host.clone())
            .with_context("port", attachment.port.clone())
            .with_context("occupied", existing));
        }
        attachments.insert(record.path.clone(), attachment);
    }

    for start in attachments.keys().map(String::as_str) {
        let mut seen = HashSet::new();
        let mut cursor = start;
        while let Some(attachment) = attachments.get(cursor) {
            if !seen.insert(cursor) {
                return Err(Error::invalid_input(format!("model attachment cycle reaches `{cursor}`"))
                    .with_context("model", start.to_owned())
                    .with_context("cycle", cursor.to_owned()));
            }
            cursor = attachment.host.as_str();
        }
    }

    // One placement may be listed by an aggregate parent record and its owning
    // child record; two records at the same depth claiming it is ambiguous.
    let depths = model_depths(&records, &attachments);
    let mut owners: HashMap<u32, (&str, u32)> = HashMap::new();
    for record in document.models() {
        let depth = depths.get(record.path.as_str()).copied().unwrap_or(0);
        for object in &record.objects {
            match owners.get(object) {
                Some((existing, existing_depth)) if *existing_depth == depth && *existing != record.path.as_str() => {
                    return Err(Error::invalid_input(format!(
                        "object {object} is claimed by both `{existing}` and `{}`",
                        record.path
                    ))
                    .with_context("object", object.to_string()));
                }
                Some((_, existing_depth)) if *existing_depth > depth => {}
                _ => {
                    owners.insert(*object, (record.path.as_str(), depth));
                }
            }
        }
    }
    Ok(())
}

fn model_depths(records: &HashMap<&str, &ModelInstanceRecord>, attachments: &HashMap<String, Attachment>) -> HashMap<String, u32> {
    let mut depths = HashMap::new();
    for path in records.keys() {
        let mut cursor: &str = path;
        let mut depth = 0u32;
        let mut guard = 0usize;
        while let Some(attachment) = attachments.get(cursor) {
            depth += 1;
            cursor = attachment.host.as_str();
            guard += 1;
            if guard > records.len() {
                break;
            }
        }
        depths.insert((*path).to_owned(), depth);
    }
    depths
}

fn world_of(
    path: &str,
    records: &HashMap<&str, &ModelInstanceRecord>,
    attachments: &HashMap<String, Attachment>,
    memo: &mut HashMap<String, Affine3>,
    visiting: &mut HashSet<String>,
) -> Result<Affine3, Error> {
    if let Some(world) = memo.get(path) {
        return Ok(*world);
    }
    if !visiting.insert(path.to_owned()) {
        return Err(Error::invalid_input(format!("model attachment cycle reaches `{path}`")));
    }
    let record = records
        .get(path)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{path}` does not exist")))?;
    let world = if let Some(attachment) = attachments.get(path) {
        let host_world = world_of(attachment.host.as_str(), records, attachments, memo, visiting)?;
        let host = records.get(attachment.host.as_str()).expect("validated host exists");
        let port = host.ports.get(&attachment.port).expect("validated port exists");
        host_world.then(&port_affine(port)?).then(&attachment.offset.affine()?)
    }
    else {
        parse_trs(record, ROOT_PREFIX)?.unwrap_or_default().affine()?
    };
    visiting.remove(path);
    memo.insert(path.to_owned(), world);
    Ok(world)
}

/// Resolves every model instance root, attachment and public port in world space.
///
/// # Errors
/// The same diagnostics as [`validate_models`].
pub fn resolved_models(document: &MeshDocument) -> Result<Vec<ResolvedModel>, Error> {
    validate_models(document)?;
    let records: HashMap<&str, &ModelInstanceRecord> =
        document.models().iter().map(|record| (record.path.as_str(), record)).collect();
    let mut attachments = HashMap::new();
    for record in document.models() {
        if let Some(attachment) = parse_attachment(record)? {
            attachments.insert(record.path.clone(), attachment);
        }
    }
    let mut memo = HashMap::new();
    let mut resolved = Vec::with_capacity(document.models().len());
    for record in document.models() {
        let world = world_of(record.path.as_str(), &records, &attachments, &mut memo, &mut HashSet::new())?;
        let world_rotation = quat_of(&world);
        let world_quat = quat_from_array(world_rotation);
        let mut ports = BTreeMap::new();
        for (name, port) in &record.ports {
            if name.starts_with("$o3d/") {
                continue;
            }
            let point = world.apply_point(port.point);
            let local_rotation = port.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let rotation = world_quat.mul(&quat_from_array(local_rotation)).normalize().unwrap_or(Quat::IDENTITY);
            let rotate = |vector: Vec3| world_quat.rotate(vector);
            let (capability, version) = port_meta(record, name)?;
            ports.insert(
                name.clone(),
                ResolvedModelPort {
                    name: name.clone(),
                    point,
                    normal: port.normal.map(rotate),
                    up: port.up.map(rotate),
                    rotation: port.rotation.map(|_| [rotation.x, rotation.y, rotation.z, rotation.w]),
                    capability,
                    version,
                },
            );
        }
        let attachment = attachments.get(record.path.as_str());
        resolved.push(ResolvedModel {
            key: record.key.clone(),
            path: record.path.clone(),
            definition_key: record.definition_key.clone(),
            translation: world.t,
            rotation: world_rotation,
            host: attachment.map(|entry| entry.host.clone()),
            port: attachment.map(|entry| entry.port.clone()),
            port_capability: attachment.map(|entry| entry.capability.clone()),
            port_version: attachment.map(|entry| entry.version),
            ports,
        });
    }
    Ok(resolved)
}

/// Metadata answered after attaching one model instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedModel {
    /// Child instance path.
    pub child: String,
    /// Host instance path.
    pub host: String,
    /// Host port name.
    pub port: String,
    /// Capability the relation is bound to.
    pub capability: String,
    /// Interface version the relation is bound to.
    pub version: u32,
}

/// Removes the reserved relation and transform keys from a record.
fn strip_prefix(record: &mut ModelInstanceRecord, prefix: &str) {
    record.params.retain(|key, _| !key.starts_with(prefix));
}

/// Attaches one existing model instance to a named host port.
///
/// The relation stores the requested capability and version; when either is
/// omitted it adopts the host port's declared contract. The complete graph is
/// validated before returning.
///
/// # Errors
/// Missing child or host, missing port, capability or version mismatch, an
/// occupied port, a cycle or an invalid transform.
pub fn attach_model(
    document: &mut MeshDocument,
    child: &str,
    host: &str,
    port: &str,
    capability: Option<&str>,
    version: Option<u32>,
    offset: Trs,
) -> Result<AttachedModel, Error> {
    let child_index = document
        .models()
        .iter()
        .position(|record| record.path == child)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{child}` does not exist")))?;
    let host_record = document
        .models()
        .iter()
        .find(|record| record.path == host)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{host}` does not exist")))?;
    if !host_record.ports.contains_key(port) {
        return Err(Error::invalid_input(format!("host `{host}` has no port `{port}`"))
            .with_context("host", host.to_owned())
            .with_context("port", port.to_owned()));
    }
    let (declared_capability, declared_version) = port_meta(host_record, port)?;
    let capability = capability.map(str::to_owned).unwrap_or_else(|| declared_capability.clone());
    let version = version.unwrap_or(declared_version);
    if capability != declared_capability {
        return Err(Error::invalid_input(format!(
            "port `{port}` on host `{host}` provides capability `{declared_capability}`, not `{capability}`"
        ))
        .with_context("capability", capability.clone())
        .with_context("available", declared_capability.clone()));
    }
    if version != declared_version {
        return Err(Error::invalid_input(format!(
            "port `{port}` on host `{host}` is version {declared_version}, attachment needs version {version}"
        ))
        .with_context("capability", capability.clone())
        .with_context("version", version.to_string())
        .with_context("available", declared_version.to_string()));
    }
    {
        let mut record = document.models()[child_index].clone();
        strip_prefix(&mut record, "$o3d/offset.");
        strip_prefix(&mut record, "$o3d/root.");
        record.params.remove(HOST_KEY);
        record.params.remove(PORT_KEY);
        record.params.remove(PORT_CAPABILITY_KEY);
        record.params.remove(PORT_VERSION_KEY);
        for (key, value) in attachment_entries(host, port, &capability, version, offset) {
            record.params.insert(key, value);
        }
        document.upsert_model(record)?;
    }
    Ok(AttachedModel { child: child.to_owned(), host: host.to_owned(), port: port.to_owned(), capability, version })
}

/// Detaches one attached model instance and hides its visible placements while
/// keeping its definitions and record for a later re-attach.
///
/// # Errors
/// Missing instance or an instance that carries no host relation.
pub fn detach_model(document: &mut MeshDocument, path: &str) -> Result<(), Error> {
    let index = document
        .models()
        .iter()
        .position(|record| record.path == path)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{path}` does not exist")))?;
    if !document.models()[index].params.contains_key(HOST_KEY) {
        return Err(Error::invalid_input(format!("model instance `{path}` is not attached")));
    }
    let objects = document.models()[index].objects.clone();
    let mut record = document.models()[index].clone();
    strip_prefix(&mut record, "$o3d/offset.");
    record.params.remove(HOST_KEY);
    record.params.remove(PORT_KEY);
    record.params.remove(PORT_CAPABILITY_KEY);
    record.params.remove(PORT_VERSION_KEY);
    document.upsert_model(record)?;
    for object in objects {
        document.set_object_visible(media_mesh::ObjectId(object), false)?;
    }
    Ok(())
}

/// Replaces one model instance's root placement.
///
/// # Errors
/// Missing instance or an invalid transform.
pub fn set_model_root(document: &mut MeshDocument, path: &str, transform: Trs) -> Result<(), Error> {
    let index = document
        .models()
        .iter()
        .position(|record| record.path == path)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{path}` does not exist")))?;
    transform.affine()?;
    let mut record = document.models()[index].clone();
    strip_prefix(&mut record, ROOT_PREFIX);
    for (key, value) in root_entries(transform) {
        record.params.insert(key, value);
    }
    document.upsert_model(record)?;
    Ok(())
}

/// Declares one port's capability and interface version.
///
/// # Errors
/// Missing instance or port, or an invalid version.
pub fn set_model_port(document: &mut MeshDocument, path: &str, port: &str, capability: &str, version: u32) -> Result<(), Error> {
    let index = document
        .models()
        .iter()
        .position(|record| record.path == path)
        .ok_or_else(|| Error::invalid_input(format!("model instance `{path}` does not exist")))?;
    if !document.models()[index].ports.contains_key(port) {
        return Err(Error::invalid_input(format!("model instance `{path}` has no port `{port}`")));
    }
    let mut record = document.models()[index].clone();
    record.params.remove(&format!("{PORT_META_PREFIX}{port}.capability"));
    record.params.remove(&format!("{PORT_META_PREFIX}{port}.version"));
    for (key, value) in port_meta_entries(port, capability, version) {
        record.params.insert(key, value);
    }
    document.upsert_model(record)?;
    Ok(())
}

/// Returns a derived document with every model instance's world placement
/// baked onto its owned objects. The source document stays untouched.
///
/// # Errors
/// The same diagnostics as [`validate_models`] or a failed transform.
pub fn resolve_models(document: &MeshDocument) -> Result<MeshDocument, Error> {
    validate_models(document)?;
    if document.models().is_empty() {
        return Ok(document.clone());
    }
    let records: HashMap<&str, &ModelInstanceRecord> =
        document.models().iter().map(|record| (record.path.as_str(), record)).collect();
    let mut attachments = HashMap::new();
    for record in document.models() {
        if let Some(attachment) = parse_attachment(record)? {
            attachments.insert(record.path.clone(), attachment);
        }
    }
    let depths = model_depths(&records, &attachments);
    let mut owners: HashMap<u32, (&str, u32)> = HashMap::new();
    for record in document.models() {
        let depth = depths.get(record.path.as_str()).copied().unwrap_or(0);
        for object in &record.objects {
            match owners.get(object) {
                Some((_, existing)) if *existing >= depth => {}
                _ => {
                    owners.insert(*object, (record.path.as_str(), depth));
                }
            }
        }
    }
    let mut memo = HashMap::new();
    let mut world_by_path = HashMap::new();
    for record in document.models() {
        let world = world_of(record.path.as_str(), &records, &attachments, &mut memo, &mut HashSet::new())?;
        world_by_path.insert(record.path.clone(), world);
    }
    let mut resolved = document.clone();
    for (object, (path, _)) in owners {
        let world = world_by_path
            .get(path)
            .copied()
            .ok_or_else(|| Error::invalid_input(format!("model instance `{path}` has no resolved transform")))?;
        if world == Affine3::IDENTITY {
            continue;
        }
        let local = resolved
            .object(media_mesh::ObjectId(object))
            .map(|entry| entry.transform)
            .ok_or_else(|| Error::invalid_input(format!("object {object} does not exist")))?;
        resolved.set_object_transform(media_mesh::ObjectId(object), world.then(&local))?;
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_mesh::ModelPortRecord;

    fn record(path: &str, objects: Vec<u32>, ports: Vec<(&str, [f32; 3], Option<[f32; 4]>)>, params: Vec<(String, ModelParamValue)>) -> ModelInstanceRecord {
        ModelInstanceRecord {
            key: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: path.to_owned(),
            definition_key: path.to_owned(),
            params: params.into_iter().collect(),
            ports: ports
                .into_iter()
                .map(|(name, point, rotation)| (name.to_owned(), ModelPortRecord { point, normal: None, up: None, rotation }))
                .collect(),
            objects,
            definitions: Vec::new(),
        }
    }

    #[test]
    fn root_and_attachment_compose_once_in_order() {
        let quart = (0.5f32).sqrt();
        let mut document = MeshDocument::new();
        let host_params = root_entries(Trs {
            translation: [100.0, 0.0, 0.0],
            rotation: [0.0, quart, 0.0, quart],
            ..Trs::default()
        });
        document
            .upsert_model(record("host", vec![], vec![("shoulder", [0.0, 100.0, 20.0], Some([0.0, 0.0, quart, quart]))], host_params))
            .unwrap();
        let mut offset = Trs::default();
        offset.translation = [10.0, 0.0, 0.0];
        let child_params = attachment_entries("host", "shoulder", "shoulder", 1, offset);
        document.upsert_model(record("child", vec![], vec![("marker", [0.0, 0.0, 0.0], None)], child_params)).unwrap();
        let resolved = resolved_models(&document).expect("resolved");
        let child = resolved.iter().find(|entry| entry.path == "child").expect("child");
        assert!((child.translation[0] - 120.0).abs() < 1e-3, "{:?}", child.translation);
        assert!((child.translation[1] - 110.0).abs() < 1e-3, "{:?}", child.translation);
        assert!(child.translation[2].abs() < 1e-3, "{:?}", child.translation);
        assert_eq!(child.host.as_deref(), Some("host"));
        assert_eq!(child.port.as_deref(), Some("shoulder"));
    }

    #[test]
    fn a_missing_capability_or_version_is_refused_by_name() {
        let mut document = MeshDocument::new();
        document
            .upsert_model(record("host", vec![], vec![("back", [0.0, 0.0, 20.0], None)], vec![]))
            .unwrap();
        let params = attachment_entries("host", "back", "arm.sleeve", 2, Trs::default());
        document.upsert_model(record("sleeve", vec![], vec![], params)).unwrap();
        let error = validate_models(&document).expect_err("capability mismatch");
        assert!(error.message.contains("arm.sleeve"), "{}", error.message);
        assert!(error.context().iter().any(|(key, value)| *key == "capability" && value == "arm.sleeve"));
    }
}
