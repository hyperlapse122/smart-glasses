// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

use super::{HealthExport, HealthSource, Result, StorageError, files::Files};
use crate::gomore::{GoMoreFrame, GoMoreRawStore, go_more_parse_frame};
use std::collections::VecDeque;

const MAX_FRAMES: u32 = 2000;

impl HealthSource {
    fn names(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Self::Legacy => ("go_more_raw.tsv", "go_more_raw_export.tsv", None),
            Self::Hardware => (
                "go_more_raw.hardware.tsv",
                "go_more_raw_export.hardware.tsv",
                Some("hardware"),
            ),
            Self::Renode => (
                "go_more_raw.renode.tsv",
                "go_more_raw_export.renode.tsv",
                Some("renode"),
            ),
            Self::Unknown => (
                "go_more_raw.unknown.tsv",
                "go_more_raw_export.unknown.tsv",
                Some("unknown"),
            ),
        }
    }
}

pub(super) struct History {
    store: GoMoreRawStore,
    loaded: bool,
    dirty: bool,
}

impl Default for History {
    fn default() -> Self {
        Self {
            store: GoMoreRawStore::new(String::new()),
            loaded: false,
            dirty: false,
        }
    }
}

impl History {
    pub(super) fn initialize(&mut self, files: &Files, source: HealthSource) -> Result<()> {
        let (raw, _, _) = source.names();
        self.load_and_merge(files, raw)?;
        if self.dirty {
            files.write(raw, &self.store.raw_tsv().map_err(unavailable)?)?;
            self.dirty = false;
        }
        Ok(())
    }

    pub(super) fn append(
        &mut self,
        files: &Files,
        source: HealthSource,
        frame: GoMoreFrame,
    ) -> Result<()> {
        if !matches!(frame.module_wire, 2 | 3) {
            return Ok(());
        }
        self.store.append(frame).map_err(unavailable)?;
        self.dirty = true;
        self.initialize(files, source)
    }

    pub(super) fn frames(&self, limit: u32) -> Result<Vec<GoMoreFrame>> {
        self.store.load(limit).map_err(unavailable)
    }

    pub(super) fn count(&self) -> Result<u32> {
        self.store.count().map_err(unavailable)
    }

    pub(super) fn export(
        &mut self,
        files: &Files,
        source: HealthSource,
    ) -> Result<Option<HealthExport>> {
        let (raw, export, label) = source.names();
        self.load_and_merge(files, raw)?;
        let Some(text) = self.store.export_text().map_err(unavailable)? else {
            return Ok(None);
        };
        let text = match label {
            Some(label) => format!("# Transport source: {label}\n{text}"),
            None => text,
        };
        files.write(export, &text)?;
        Ok(Some(HealthExport {
            file: export.into(),
            text,
        }))
    }

    pub(super) fn clear(&mut self, files: &Files, source: HealthSource) -> Result<()> {
        let (raw, export, _) = source.names();
        files.clear(export)?;
        files.clear(raw)?;
        self.store.clear().map_err(unavailable)?;
        self.loaded = true;
        self.dirty = false;
        Ok(())
    }

    fn load_and_merge(&mut self, files: &Files, raw: &str) -> Result<()> {
        if self.loaded {
            return Ok(());
        }
        if let Some(text) = files.read(raw)? {
            // The public raw parser accepts partial records for diagnostics.
            // A disk load must never silently repair an unreadable file on append.
            let mut frames = VecDeque::new();
            let mut trimmed = false;
            for (index, line) in text.lines().enumerate() {
                if line.trim().is_empty() || line.starts_with('#') {
                    continue;
                }
                let mut fields = line.split('\t');
                let valid = fields.clone().count() == 10
                    && fields
                        .by_ref()
                        .skip(1)
                        .take(4)
                        .all(|field| field.parse::<u8>().is_ok());
                let frame = go_more_parse_frame(line.into())
                    .filter(|_| valid)
                    .ok_or_else(|| StorageError::Io {
                        action: "read".into(),
                        file: raw.into(),
                        detail: format!("Invalid health record on line {}", index + 1),
                    })?;
                if matches!(frame.module_wire, 2 | 3) {
                    if frames.len() == MAX_FRAMES as usize {
                        frames.pop_front();
                        trimmed = true;
                    }
                    frames.push_back(frame);
                }
            }
            let merged = GoMoreRawStore::new(String::new());
            for frame in frames.into_iter().chain(self.frames(MAX_FRAMES)?) {
                merged.append(frame).map_err(unavailable)?;
            }
            // Persist an actual retention trim only after all rows validate.
            // A read of a mixed legacy file alone must not discard other modules.
            self.dirty |= trimmed;
            self.store = merged;
        }
        self.loaded = true;
        Ok(())
    }
}

fn unavailable(_: crate::SdkError) -> StorageError {
    StorageError::Unavailable
}
