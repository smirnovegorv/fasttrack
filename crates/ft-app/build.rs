//! Подставляет в сборку дату, коммит, профиль и версию egui.
//!
//! Без этого окно «О программе» и `--version` показывали бы только `0.1.0`:
//! по такой версии нельзя отличить сборку с исправлением от сборки без него,
//! а именно это первым делом спрашивают в сообщении об ошибке.
//!
//! Все значения приходят в код через `cargo:rustc-env` и читаются в
//! [`build_info`](../src/build_info.rs).

use std::path::Path;
use std::process::Command;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("каталог пакета знает cargo");
    let workspace = Path::new(&manifest)
        .parent()
        .and_then(Path::parent)
        .expect("пакет лежит внутри workspace");

    // Кеш сборки не должен скрывать свежие значения: пересобираем при правке
    // скрипта и списка зависимостей.
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-changed={}",
        workspace.join("Cargo.lock").display()
    );
    watch_git(workspace);

    let date = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let commit = git_commit(workspace).unwrap_or_else(|| "неизвестен".to_owned());
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_owned());
    let target = std::env::var("TARGET").unwrap_or_else(|_| "неизвестна".to_owned());
    let egui = egui_version(workspace).unwrap_or_else(|| "неизвестна".to_owned());

    println!("cargo:rustc-env=FT_BUILD_DATE={date}");
    println!("cargo:rustc-env=FT_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=FT_PROFILE={profile}");
    println!("cargo:rustc-env=FT_TARGET={target}");
    println!("cargo:rustc-env=FT_EGUI_VERSION={egui}");
}

/// Просит cargo пересобирать пакет, когда меняется текущий коммит.
///
/// `.git/HEAD` — это ссылка на ветку, и при коммите она не меняется. Меняются
/// файл ветки и журнал ссылок: без них дата и хэш в сборке остались бы от
/// прошлого коммита (проверено на себе: `--version` показывал старый).
fn watch_git(workspace: &Path) {
    let git = workspace.join(".git");
    let mut watched = vec![git.join("HEAD"), git.join("logs/HEAD")];

    if let Ok(head) = std::fs::read_to_string(git.join("HEAD")) {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            watched.push(git.join(reference));
        }
    }

    for path in watched {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

/// Короткий хэш текущего коммита. Сборка без git (архив исходников) — не ошибка.
fn git_commit(workspace: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(workspace)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let commit = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!commit.is_empty()).then_some(commit)
}

/// Версия egui из `Cargo.lock`: так она не разойдётся с настоящей.
fn egui_version(workspace: &Path) -> Option<String> {
    let lock = std::fs::read_to_string(workspace.join("Cargo.lock")).ok()?;
    let mut lines = lock.lines();

    while let Some(line) = lines.next() {
        if line.trim() != "name = \"egui\"" {
            continue;
        }
        let version = lines.next()?.trim();
        return version
            .strip_prefix("version = \"")?
            .strip_suffix('"')
            .map(str::to_owned);
    }

    None
}
