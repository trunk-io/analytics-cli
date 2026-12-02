use std::{
    collections::{HashSet, VecDeque},
    env, fs, io,
    path::PathBuf,
};

use prost_types::{DescriptorProto, FileDescriptorSet};
use protox::prost::Message;

const BUILD_EVENT: &str = ".build_event_stream.BuildEvent";

// The only payloads the CLI reads and re-uploads; the rest of the schema is dead binary weight.
const KEPT_PAYLOADS: [&str; 2] = ["test_result", "test_summary"];

fn main() -> io::Result<()> {
    let protos = std::fs::read_dir("proto")?
        .filter(|a| {
            if let Ok(a) = a {
                a.file_type().unwrap().is_file()
            } else {
                false
            }
        })
        .map(|a| a.map(|a| a.path().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>, _>>()?;

    let mut file_descriptors = protox::compile(&protos, ["proto/"]).unwrap();
    prune_to_kept_payloads(&mut file_descriptors);
    let file_descriptors_bytes = file_descriptors.encode_to_vec();

    let descriptor_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("proto_descriptor.bin");
    fs::write(&descriptor_path, &file_descriptors_bytes).unwrap();

    prost_build::Config::new()
        .file_descriptor_set_path(&descriptor_path)
        .compile_well_known_types()
        // Override prost-types with pbjson-types
        .extern_path(".google.protobuf", "::pbjson_types")
        .compile_fds(file_descriptors)?;

    pbjson_build::Builder::new()
        .register_descriptors(&file_descriptors_bytes)?
        .ignore_unknown_fields()
        .ignore_unknown_enum_variants()
        .build(&["."])?;

    Ok(())
}

/// Field numbers are untouched, so dropped payloads decode as unknown fields and kept ones as before.
fn prune_to_kept_payloads(set: &mut FileDescriptorSet) {
    let build_event = set
        .file
        .iter_mut()
        .filter(|file| file.package() == "build_event_stream")
        .flat_map(|file| file.message_type.iter_mut())
        .find(|message| message.name() == "BuildEvent")
        .expect("build_event_stream.BuildEvent");
    let payload = build_event
        .oneof_decl
        .iter()
        .position(|oneof| oneof.name() == "payload")
        .expect("BuildEvent.payload") as i32;
    build_event.field.retain(|field| {
        field.oneof_index != Some(payload) || KEPT_PAYLOADS.contains(&field.name())
    });

    let mut reachable = HashSet::from([BUILD_EVENT.to_string()]);
    let mut queue = VecDeque::from([BUILD_EVENT.to_string()]);
    while let Some(name) = queue.pop_front() {
        let Some(message) = find_message(set, &name) else {
            continue;
        };
        let mut referenced = Vec::new();
        collect_referenced_types(message, &mut referenced);
        for type_name in referenced {
            let top_level = top_level_type(set, &type_name);
            if reachable.insert(top_level.clone()) {
                queue.push_back(top_level);
            }
        }
    }

    for file in &mut set.file {
        let package = format!(".{}", file.package());
        file.message_type
            .retain(|message| reachable.contains(&format!("{package}.{}", message.name())));
        file.enum_type
            .retain(|enumeration| reachable.contains(&format!("{package}.{}", enumeration.name())));
        file.service.clear();
        // Its locations index into the unpruned declarations, which prost-build would misread.
        file.source_code_info = None;
    }
}

fn collect_referenced_types(message: &DescriptorProto, out: &mut Vec<String>) {
    out.extend(
        message
            .field
            .iter()
            .filter(|field| !field.type_name().is_empty())
            .map(|field| field.type_name().to_string()),
    );
    for nested in &message.nested_type {
        collect_referenced_types(nested, out);
    }
}

fn find_message<'a>(set: &'a FileDescriptorSet, name: &str) -> Option<&'a DescriptorProto> {
    set.file.iter().find_map(|file| {
        let prefix = format!(".{}.", file.package());
        let local = name.strip_prefix(&prefix)?;
        file.message_type
            .iter()
            .find(|message| message.name() == local)
    })
}

fn top_level_type(set: &FileDescriptorSet, type_name: &str) -> String {
    set.file
        .iter()
        .filter_map(|file| {
            let prefix = format!(".{}.", file.package());
            let local = type_name.strip_prefix(&prefix)?;
            let outer = local.split('.').next()?;
            let declared = file.message_type.iter().any(|m| m.name() == outer)
                || file.enum_type.iter().any(|e| e.name() == outer);
            declared.then(|| format!("{prefix}{outer}"))
        })
        .max_by_key(String::len)
        .unwrap_or_else(|| type_name.to_string())
}
