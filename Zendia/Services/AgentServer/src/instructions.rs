/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Standing user instructions persisted in `<profile>/zendia/agent/instructions.json`
//! with attached files copied into `instruction-files/<id>/<safe>`.
//!
//! Ported from `ZendiaAgentInstructions.sys.mjs`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_INSTRUCTION_TITLE_CHARS: usize = 80;
pub const MAX_INSTRUCTION_CHARS: usize = 4000;
pub const MAX_INSTRUCTION_FILE_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedInstructionFile {
    pub name: String,
    pub size: u64,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedInstruction {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub enabled: bool,
    pub file: Option<SavedInstructionFile>,
}

#[derive(Default, Serialize, Deserialize)]
struct InstructionsDisk {
    #[serde(default)]
    instructions: Vec<SavedInstruction>,
}

fn valid_file(file: Option<SavedInstructionFile>, files_dir: &Path) -> Option<SavedInstructionFile> {
    let f = file?;
    let p = Path::new(&f.path);
    if p.parent().and_then(Path::parent) != Some(files_dir) || !p.is_file() {
        return None;
    }
    Some(f)
}

pub struct InstructionStore {
    root: PathBuf,
    items: Vec<SavedInstruction>,
    next_id: u64,
}

impl InstructionStore {
    pub fn load(agent_dir: &Path) -> Self {
        let path = agent_dir.join("instructions.json");
        let files_dir = agent_dir.join("instruction-files");
        let mut items = Vec::new();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(disk) = serde_json::from_str::<InstructionsDisk>(&raw)
        {
            for mut item in disk.instructions {
                item.title = item.title.chars().take(MAX_INSTRUCTION_TITLE_CHARS).collect();
                item.text = item.text.chars().take(MAX_INSTRUCTION_CHARS).collect();
                item.file = valid_file(item.file, &files_dir);
                items.push(item);
            }
        }
        let next_id = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        Self {
            root: agent_dir.to_path_buf(),
            items,
            next_id,
        }
    }

    pub fn items(&self) -> &[SavedInstruction] {
        &self.items
    }

    fn files_dir(&self) -> PathBuf {
        self.root.join("instruction-files")
    }

    fn json_path(&self) -> PathBuf {
        self.root.join("instructions.json")
    }

    fn save(&self) {
        let _ = fs::create_dir_all(&self.root);
        let disk = InstructionsDisk {
            instructions: self.items.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&disk) {
            let path = self.json_path();
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, &path).is_err() {
                let _ = fs::write(&path, &json);
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    pub fn add(&mut self) -> SavedInstruction {
        let item = SavedInstruction {
            id: self.next_id,
            title: String::new(),
            text: String::new(),
            enabled: true,
            file: None,
        };
        self.next_id += 1;
        self.items.push(item.clone());
        self.save();
        item
    }

    pub fn update(&mut self, id: u64, enabled: Option<bool>, title: Option<String>, text: Option<String>) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        if let Some(e) = enabled {
            item.enabled = e;
        }
        if let Some(t) = title {
            item.title = t.chars().take(MAX_INSTRUCTION_TITLE_CHARS).collect();
        }
        if let Some(t) = text {
            item.text = t.chars().take(MAX_INSTRUCTION_CHARS).collect();
        }
        self.save();
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        if self.items.len() == before {
            return false;
        }
        let _ = fs::remove_dir_all(self.files_dir().join(id.to_string()));
        self.save();
        true
    }

    pub fn set_file(&mut self, id: u64, source_path: Option<(&str, &str)>) -> Result<(), String> {
        if !self.items.iter().any(|i| i.id == id) {
            return Err(format!("Unknown instruction {id}"));
        }
        let dest_dir = self.files_dir().join(id.to_string());
        let Some((name, src)) = source_path else {
            if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                item.file = None;
            }
            let _ = fs::remove_dir_all(&dest_dir);
            self.save();
            return Ok(());
        };
        let meta = fs::metadata(src).map_err(|_| "could not be read".to_string())?;
        if meta.is_dir() {
            return Err("is a folder".to_string());
        }
        if meta.len() > MAX_INSTRUCTION_FILE_BYTES {
            return Err("is over 25 MB".to_string());
        }
        let safe_raw: String = name
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let safe_trimmed: String = safe_raw
            .chars()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let safe_trimmed = safe_trimmed.trim_matches([' ', '.']).to_string();
        let safe = if safe_trimmed.is_empty() || safe_trimmed == "." || safe_trimmed == ".." {
            "file".to_string()
        } else {
            safe_trimmed
        };
        let _ = fs::remove_dir_all(&dest_dir);
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let copy = dest_dir.join(&safe);
        fs::copy(src, &copy).map_err(|e| e.to_string())?;
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.file = Some(SavedInstructionFile {
                name: safe,
                size: meta.len(),
                path: copy.to_string_lossy().into_owned(),
            });
        }
        self.save();
        Ok(())
    }

    pub fn prompt_block(&self) -> String {
        self.items
            .iter()
            .filter(|i| i.enabled && (!i.text.trim().is_empty() || i.file.is_some()))
            .enumerate()
            .map(|(idx, item)| {
                let title = if item.title.trim().is_empty() {
                    format!("Instruction {}", idx + 1)
                } else {
                    item.title.trim().to_string()
                };
                let text = item
                    .text
                    .trim()
                    .lines()
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n  ");
                let file = item
                    .file
                    .as_ref()
                    .map(|f| format!("\n  File: {}", f.path))
                    .unwrap_or_default();
                format!("- {title}: {text}{file}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn enabled_file_names(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|i| i.enabled)
            .filter_map(|i| i.file.as_ref().map(|f| f.name.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_persists_and_formats_prompt_block() {
        let dir = std::env::temp_dir().join(format!("zendia-instr-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = InstructionStore::load(&dir);
        let item = store.add();
        let long_title = "T".repeat(140);
        store.update(
            item.id,
            Some(true),
            Some(long_title),
            Some("Be concise.\nUse bullets.".to_string()),
        );
        assert_eq!(store.items()[0].title.chars().count(), MAX_INSTRUCTION_TITLE_CHARS);
        store.update(item.id, None, Some("Style".to_string()), None);
        let reloaded = InstructionStore::load(&dir);
        assert_eq!(reloaded.items().len(), 1);
        assert_eq!(reloaded.prompt_block(), "- Style: Be concise.\n  Use bullets.");
        let _ = fs::remove_dir_all(&dir);
    }
}
