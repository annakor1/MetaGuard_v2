use metaguard_core::{
    AppError, ApplyOptions, DeleteScope, MetadataSnapshot, ReadEngine, ReadService, TagChange,
    TagQuery, WriteService,
};
use metaguard_engines::LibraryEngine;
use metaguard_platform::{probe_file, PlatformFs};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error [{}]: {e}", e.code());
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), AppError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
            print_help();
            Ok(())
        }
        [cmd] if cmd == "help" || cmd == "--help" || cmd == "-h" => {
            print_help();
            Ok(())
        }
        [cmd] if cmd == "version" || cmd == "--version" => {
            println!("MetaGuard CLI {}", env!("CARGO_PKG_VERSION"));
            println!("engine: {}", LibraryEngine::new().version());
            Ok(())
        }
        [cmd, path] if cmd == "probe" => {
            let snapshot = load(path)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&snapshot.document).unwrap()
            );
            Ok(())
        }
        [cmd, path] if cmd == "tags" => {
            let snapshot = load(path)?;
            print_tags(&snapshot);
            Ok(())
        }
        [cmd, path, flag] if cmd == "tags" && flag == "--json" => {
            let snapshot = load(path)?;
            let page = ReadService::query(
                &snapshot,
                &TagQuery {
                    limit: 1000,
                    ..Default::default()
                },
            );
            println!("{}", serde_json::to_string_pretty(&page.items).unwrap());
            Ok(())
        }
        [cmd, path, tag, value] if cmd == "set" => {
            let snapshot = load(path)?;
            let changes = vec![TagChange::Set {
                engine_ref: tag.clone(),
                value: value.clone(),
            }];
            apply(&snapshot, &changes)
        }
        [cmd, path, tag] if cmd == "delete" => {
            let snapshot = load(path)?;
            let changes = vec![TagChange::Delete {
                engine_ref: tag.clone(),
            }];
            apply(&snapshot, &changes)
        }
        [cmd, path] if cmd == "delete-all" => {
            let snapshot = load(path)?;
            let changes = vec![TagChange::DeleteAll {
                scope: DeleteScope {
                    preserve_color_profile: true,
                    preserve_orientation: true,
                    ..Default::default()
                },
            }];
            apply(&snapshot, &changes)
        }
        _ => {
            print_help();
            Err(AppError::Internal("unknown command".to_string()))
        }
    }
}

fn load(path: &str) -> Result<MetadataSnapshot, AppError> {
    let (probe, fingerprint) = probe_file(path)?;
    let engine = LibraryEngine::new();
    ReadService::build_snapshot(&probe, fingerprint, &engine)
}

fn apply(snapshot: &MetadataSnapshot, changes: &[TagChange]) -> Result<(), AppError> {
    let engine = LibraryEngine::new();
    let fs = PlatformFs;
    let result = WriteService::apply(
        snapshot,
        changes,
        &engine,
        &engine,
        &fs,
        &ApplyOptions { backup: true },
    )?;
    println!("{}", serde_json::to_string_pretty(&result).unwrap());
    Ok(())
}

fn print_tags(snapshot: &MetadataSnapshot) {
    let page = ReadService::query(
        snapshot,
        &TagQuery {
            limit: 1000,
            ..Default::default()
        },
    );
    println!("file:   {}", snapshot.document.display_name);
    println!(
        "format: {} ({:?})",
        snapshot.document.format.display_name, snapshot.document.format.family
    );
    println!("write:  {}", snapshot.document.capabilities.can_write_tags);
    println!("tags:   {} ({} groups)", page.total, snapshot.groups.len());
    println!();
    println!("{:<12} {:<28} {:<6} VALUE", "GROUP", "TAG", "WRITE");
    for tag in &page.items {
        println!(
            "{:<12} {:<28} {:<6} {}",
            tag.key.group.0,
            tag.key.name,
            if tag.writable { "yes" } else { "no" },
            truncate(&tag.value.display(), 90)
        );
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn print_help() {
    println!("MetaGuard CLI");
    println!("  metaguard probe <file>        show format and capabilities");
    println!("  metaguard tags <file>         list tags");
    println!("  metaguard tags <file> --json  list tags as JSON");
    println!("  metaguard set <file> <group:tag> <value>  edit tag");
    println!("  metaguard delete <file> <group:tag>       delete tag");
    println!("  metaguard delete-all <file>               delete all metadata");
    println!("  metaguard version             version info");
}
