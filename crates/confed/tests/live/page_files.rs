use crate::failure::{Failure, Result};
use std::path::{Path, PathBuf};

pub fn read(file: &Path) -> Result<String> {
    std::fs::read_to_string(file).map_err(|e| Failure::new(format!("{}: {e}", file.display())))
}

pub fn edit(file: &Path, from: &str, to: &str) -> Result {
    let text = read(file)?;
    if !text.contains(from) {
        return Err(Failure::new(format!(
            "{} has no {from:?}:\n{text}",
            file.display()
        )));
    }
    Ok(std::fs::write(file, text.replacen(from, to, 1))?)
}

pub fn append(file: &Path, text: &str) -> Result {
    let body = read(file)?;
    Ok(std::fs::write(file, format!("{body}\n{text}\n"))?)
}

pub fn page_id(file: &Path) -> Result<String> {
    let text = read(file)?;
    text.lines()
        .find_map(page_id_in)
        .map(str::to_string)
        .ok_or_else(|| Failure::new(format!("{} has no page_id:\n{text}", file.display())))
}

fn page_id_in(line: &str) -> Option<&str> {
    let value = line.trim().strip_prefix("page_id:")?;
    Some(value.trim().trim_matches(['\'', '"']))
}

pub fn find_file(ws: &Path, id: &str) -> Option<PathBuf> {
    page_paths(ws).into_iter().find(|path| {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines().any(|line| page_id_in(line) == Some(id))
    })
}

pub fn page_file(ws: &Path, id: &str) -> Result<PathBuf> {
    find_file(ws, id)
        .ok_or_else(|| Failure::new(format!("no file for page {id} in {}", ws.display())))
}

pub fn page_paths(ws: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![ws.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') {
                    dirs.push(path);
                }
            } else if is_page_name(&name) {
                out.push(path);
            }
        }
    }
    out
}

fn is_page_name(name: &str) -> bool {
    name.strip_suffix(".md")
        .is_some_and(|stem| !stem.ends_with(".comments") && !matches!(stem, "CLAUDE" | "AGENTS"))
}

pub fn relative_path(ws: &Path, file: &Path) -> Result<String> {
    let relative = file.strip_prefix(ws)?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

pub fn find_named(ws: &Path, name: &str) -> Result<PathBuf> {
    let mut found = walk(ws);
    found.retain(|path| path.file_name().is_some_and(|n| n == name));
    match found.as_slice() {
        [only] => Ok(only.clone()),
        _ => Err(Failure::new(format!(
            "not one {name} in {}: {found:?}",
            ws.display()
        ))),
    }
}
