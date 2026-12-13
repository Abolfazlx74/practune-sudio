//! Optional minimal `gcc` wrapper for assembling pure GAS `.S` files via GNU `as.exe`
//! on Windows `x86_64-pc-windows-gnu` environments that have GNU binutils (`as.exe`,
//! `dlltool.exe`, `ar.exe`) but no full MinGW `gcc.exe` installation.
//!
//! Only needed when building `tract-linalg` from source without MSYS2 or MSVC Build Tools.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

fn resolve_as_path() -> String {
    if let Ok(p) = env::var("PRACTUNE_GNU_AS") {
        return p;
    }
    "as.exe".to_string()
}

fn strip_c_line_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let bytes = line.as_bytes();
        let mut in_str = false;
        let mut cut = line.len();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                in_str = !in_str;
            } else if !in_str && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                cut = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "--version" || a == "-v") {
        println!("gcc (Practune GAS shim for x86_64-w64-mingw32) 14.2.0");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-dumpmachine") {
        println!("x86_64-w64-mingw32");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-E") {
        println!("#define __GNUC__ 14");
        println!("#define __MINGW32__ 1");
        println!("#define __MINGW64__ 1");
        println!("#define __x86_64__ 1");
        return ExitCode::SUCCESS;
    }

    let mut out_file: Option<String> = None;
    let mut in_files: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-o" && i + 1 < args.len() {
            out_file = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("-o") {
            if !rest.is_empty() {
                out_file = Some(rest.to_string());
                i += 1;
                continue;
            }
        }
        if a.starts_with('-') {
            if matches!(
                a.as_str(),
                "-I" | "-D" | "-U" | "-x" | "-MF" | "-MT" | "-MQ" | "-isystem"
            ) && i + 1 < args.len()
            {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        in_files.push(a.clone());
        i += 1;
    }

    if in_files.is_empty() {
        eprintln!("gcc-shim: no input files");
        return ExitCode::from(1);
    }

    let input = &in_files[0];
    if !input.to_ascii_lowercase().ends_with(".s") {
        eprintln!("gcc-shim: unsupported non-assembly input: {input}");
        return ExitCode::from(1);
    }

    let raw = match fs::read_to_string(input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("gcc-shim: failed to read {input}: {e}");
            return ExitCode::from(1);
        }
    };
    let cleaned = strip_c_line_comments(&raw);
    let mut tmp = PathBuf::from(out_file.as_deref().unwrap_or("out.o"));
    tmp.set_extension("cleaned.s");
    if let Err(e) = fs::write(&tmp, cleaned) {
        eprintln!("gcc-shim: failed to write temp {}: {e}", tmp.display());
        return ExitCode::from(1);
    }

    let as_path = resolve_as_path();
    let mut cmd = Command::new(&as_path);
    cmd.arg("--64");
    if let Some(ref out) = out_file {
        cmd.arg("-o").arg(out);
    }
    cmd.arg(&tmp);

    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("gcc-shim: failed to spawn {as_path}: {e}");
            let _ = fs::remove_file(&tmp);
            return ExitCode::from(1);
        }
    };
    let _ = fs::remove_file(&tmp);

    if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(status.code().unwrap_or(1) as u8)
    }
}
