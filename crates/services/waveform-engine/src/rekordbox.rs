//! Read-only import of the classic Device Library and its track analysis.
//! Field layouts follow Deep Symmetry's rekordbox export analysis.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use openkontrol_types::{
    analysis::{GridBeat, TrackAnalysis, WaveformPreview, MAX_GRID_BEATS, MAX_PREVIEW_POINTS},
    cue::{rekordbox_track_id, Uuid},
};
use serde::Serialize;

const MAX_DATABASE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ANALYSIS_BYTES: usize = 16 * 1024 * 1024;
const TRACK_ROW_STRINGS: usize = 0x5e;
const PAGE_HEAP: usize = 0x28;
const TAG_HEADER: usize = 12;

#[derive(Clone, Debug, Serialize)]
pub struct ExportTrack {
    pub record: u32,
    pub title: String,
    pub duration_seconds: u32,
    #[serde(skip)]
    audio_path: String,
    #[serde(skip)]
    analysis_path: String,
}

pub struct DeviceLibrary {
    root: PathBuf,
    tracks: BTreeMap<u32, ExportTrack>,
}

impl DeviceLibrary {
    pub fn open(path: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        check_local_volume(path)?;
        let database = fs::canonicalize(path)
            .map_err(|error| format!("Cannot open the selected export: {error}"))?;
        #[cfg(windows)]
        check_local_volume(&database)?;
        let named = |path: &Path, name: &str| {
            path.file_name()
                .and_then(|part| part.to_str())
                .is_some_and(|part| part.eq_ignore_ascii_case(name))
        };
        let folder = database.parent().filter(|dir| named(dir, "rekordbox"));
        let root = folder
            .and_then(Path::parent)
            .filter(|dir| named(dir, "PIONEER"))
            .and_then(Path::parent)
            .filter(|_| named(&database, "export.pdb"))
            .ok_or("Select PIONEER/rekordbox/export.pdb from a classic Device Library export")?;
        let data = read_limited(&database, MAX_DATABASE_BYTES)?;
        Ok(Self {
            root: root.into(),
            tracks: read_track_table(&data)?,
        })
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<ExportTrack> {
        let query = query.trim().to_lowercase();
        let record = query.trim_start_matches('#').parse::<u32>().ok();
        let mut matches: Vec<_> = self
            .tracks
            .values()
            .filter(|track| {
                record == Some(track.record) || track.title.to_lowercase().contains(&query)
            })
            .collect();
        matches.sort_by(|left, right| {
            left.title
                .cmp(&right.title)
                .then(left.record.cmp(&right.record))
        });
        matches.into_iter().take(limit).cloned().collect()
    }

    pub fn import(&self, library: Uuid, record: u32) -> Result<TrackAnalysis, String> {
        let track = self
            .tracks
            .get(&record)
            .ok_or("Track record is absent from the selected export")?;
        let path = self.root.join(&track.analysis_path);
        let base = self.analysis(&path, &track.audio_path)?;
        // A re-export can leave mismatched siblings behind. Display a
        // companion waveform only after its audio path agrees with the row.
        let preview = ["2EX", "EXT"]
            .into_iter()
            .find_map(|extension| {
                self.analysis(&path.with_extension(extension), &track.audio_path)
                    .ok()?
                    .waveform
            })
            .or(base.waveform);
        let analysis = TrackAnalysis {
            track: rekordbox_track_id(library, record),
            library,
            record,
            title: track.title.clone(),
            duration_seconds: track.duration_seconds,
            waveform: preview,
            grid: base.grid.unwrap_or_default(),
        };
        analysis.validate()?;
        Ok(analysis)
    }

    fn analysis(&self, path: &Path, expected_audio: &str) -> Result<AnalysisTags, String> {
        let path = fs::canonicalize(path)
            .map_err(|error| format!("Cannot open this track's analysis: {error}"))?;
        if !path.starts_with(&self.root) {
            return Err("Track analysis resolves outside the selected export".into());
        }
        let tags = read_analysis(&read_limited(&path, MAX_ANALYSIS_BYTES)?)?;
        if !tags.audio_path.eq_ignore_ascii_case(expected_audio) {
            return Err("The analysis references a different audio file. Re-export this track in rekordbox.".into());
        }
        Ok(tags)
    }
}

#[cfg(windows)]
fn check_local_volume(path: &Path) -> Result<(), String> {
    use std::path::{Component, Prefix};
    match (path.components().next(), path.is_absolute()) {
        (Some(Component::Prefix(prefix)), true)
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
        {
            Ok(())
        }
        _ => Err("Select a Device Library on a local disk or removable drive".into()),
    }
}

fn read_limited(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file =
        File::open(path).map_err(|error| format!("Cannot read rekordbox export: {error}"))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err("The export file is unsupported or exceeds the import limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > limit {
        return Err("The export file exceeds the import limit".into());
    }
    Ok(bytes)
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_track_table(data: &[u8]) -> Result<BTreeMap<u32, ExportTrack>, String> {
    let error = "Invalid or unsupported rekordbox export.pdb";
    let page_size = le32(data, 4).ok_or(error)? as usize;
    let table_count = le32(data, 8).ok_or(error)? as usize;
    if le32(data, 0) != Some(0)
        || !(512..=65_536).contains(&page_size)
        || !page_size.is_power_of_two()
        || data.len() < page_size
        || data.len() % page_size != 0
        || table_count > (page_size - 28) / 16
    {
        return Err(error.into());
    }
    let mut tables = data[28..28 + 16 * table_count]
        .chunks_exact(16)
        .filter(|table| le32(table, 0) == Some(0));
    let table = tables.next().ok_or("The export contains no track table")?;
    if tables.next().is_some() {
        return Err("The export has more than one track table".into());
    }
    let mut page_index = le32(table, 8).ok_or(error)?;
    let last = le32(table, 12).ok_or(error)?;
    let mut visited = BTreeSet::new();
    let mut tracks = BTreeMap::new();
    let mut record_ids = BTreeSet::new();
    loop {
        if page_index == 0
            || page_index as usize >= data.len() / page_size
            || !visited.insert(page_index)
        {
            return Err("The export contains an invalid track page chain".into());
        }
        let offset = page_index as usize * page_size;
        let page = &data[offset..offset + page_size];
        if le32(page, 4) != Some(page_index) || le32(page, 8) != Some(0) {
            return Err(error.into());
        }
        if page[0x1b] & 0x40 == 0 {
            for row in track_rows(page)? {
                let record = le32(row, 0x48).ok_or("Truncated rekordbox track record")?;
                if !record_ids.insert(record) {
                    return Err(format!(
                        "The export contains duplicate track record #{record}"
                    ));
                }
                if let Some(track) = parse_track(row, record) {
                    tracks.insert(record, track);
                }
            }
        }
        if page_index == last {
            return Ok(tracks);
        }
        page_index = le32(page, 12).ok_or(error)?;
    }
}

fn track_rows(page: &[u8]) -> Result<Vec<&[u8]>, String> {
    let error = "The export contains a malformed track page index";
    let count = (le16(page, 0x18).ok_or(error)? & 0x1fff) as usize;
    let index_bytes = count * 2 + count.div_ceil(16) * 4;
    let index_start = page.len().checked_sub(index_bytes).ok_or(error)?;
    let used = le16(page, 0x1e).ok_or(error)? as usize;
    let heap_end = PAGE_HEAP + used;
    if heap_end > index_start {
        return Err(error.into());
    }
    let mut offsets = BTreeMap::new();
    for row in 0..count {
        let end = page.len() - row / 16 * 36;
        let present = le16(page, end - 4).ok_or(error)? & (1 << (row % 16)) != 0;
        let offset = PAGE_HEAP + le16(page, end - 6 - row % 16 * 2).ok_or(error)? as usize;
        if offset < heap_end {
            let existing = offsets.entry(offset).or_insert(false);
            if *existing && present {
                return Err(error.into());
            }
            *existing |= present;
        } else if present {
            return Err(error.into());
        }
    }
    let mut rows = Vec::new();
    let mut entries = offsets.into_iter().peekable();
    while let Some((start, present)) = entries.next() {
        if present {
            let end = entries.peek().map_or(heap_end, |(next, _)| *next);
            rows.push(&page[start..end]);
        }
    }
    Ok(rows)
}

fn parse_track(row: &[u8], record: u32) -> Option<ExportTrack> {
    if le16(row, 0)? != 0x0024 || matches!(record, 0 | u32::MAX) {
        return None;
    }
    let string =
        |index: usize| device_string(row, usize::from(le16(row, TRACK_ROW_STRINGS + index * 2)?));
    let audio_path = normalize_path(&string(20)?)?;
    let analysis_path = normalize_path(&string(14)?)?;
    let required = ["PIONEER", "USBANLZ"];
    if !analysis_path
        .split('/')
        .zip(required)
        .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
        || analysis_path.split('/').count() < 3
        || !Path::new(&analysis_path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("DAT"))
    {
        return None;
    }
    let duration_seconds = u32::from(le16(row, 0x54)?);
    if duration_seconds == 0 {
        return None;
    }
    let title = string(17)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| format!("rekordbox #{record}"));
    Some(ExportTrack {
        record,
        title,
        duration_seconds,
        audio_path,
        analysis_path,
    })
}

fn device_string(row: &[u8], offset: usize) -> Option<String> {
    if offset < TRACK_ROW_STRINGS + 21 * 2 {
        return None;
    }
    let bytes = row.get(offset..)?;
    let flag = *bytes.first()?;
    if flag & 1 != 0 {
        let text = bytes.get(1..(flag >> 1) as usize)?;
        return Some(std::str::from_utf8(text).ok()?.into());
    }
    let text = bytes.get(4..usize::from(le16(bytes, 1)?))?;
    match flag {
        0x40 => Some(std::str::from_utf8(text).ok()?.into()),
        0x90 if text.len() % 2 == 0 => String::from_utf16(
            &text
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
        .ok(),
        _ => None,
    }
}

fn normalize_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches('/');
    if path.split('/').any(|part| {
        part.is_empty()
            || matches!(part, "." | "..")
            || part.ends_with(['.', ' '])
            || part.contains([':', '\0', '?', '*'])
    }) {
        return None;
    }
    Some(path.to_owned())
}

struct AnalysisTags {
    audio_path: String,
    waveform: Option<WaveformPreview>,
    grid: Option<Vec<GridBeat>>,
}

fn read_analysis(data: &[u8]) -> Result<AnalysisTags, String> {
    let error = "The rekordbox analysis is truncated or malformed";
    let mut at = be32(data, 4).ok_or(error)? as usize;
    if !data.starts_with(b"PMAI")
        || !(TAG_HEADER..=data.len()).contains(&at)
        || be32(data, 8) != Some(data.len() as u32)
    {
        return Err(error.into());
    }
    let mut audio_path = None;
    let mut grid = None;
    let mut previews = BTreeMap::new();
    while at < data.len() {
        let header = be32(data, at + 4).ok_or(error)? as usize;
        let size = be32(data, at + 8).ok_or(error)? as usize;
        if header < TAG_HEADER || header > size || size > data.len() - at {
            return Err(error.into());
        }
        let tag = &data[at..at + size];
        match &tag[..4] {
            b"PPTH" => {
                if audio_path.is_some() {
                    return Err("The analysis contains conflicting audio path tags".into());
                }
                let payload = tag.get(16..).ok_or(error)?;
                if be32(tag, 12) != Some(payload.len() as u32) || payload.len() % 2 != 0 {
                    return Err(error.into());
                }
                let mut units: Vec<_> = payload
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                if units.pop() != Some(0) {
                    return Err(error.into());
                }
                let text = String::from_utf16(&units).map_err(|_| error)?;
                audio_path = Some(
                    normalize_path(&text).ok_or("The analysis contains an invalid audio path")?,
                );
            }
            b"PQTZ" => {
                if grid.is_some() {
                    return Err("The analysis contains conflicting beat grids".into());
                }
                let count = be32(tag, 20).ok_or(error)? as usize;
                let entries = tag.get(24..).ok_or(error)?;
                if count > MAX_GRID_BEATS || entries.len() != count * 8 {
                    return Err(error.into());
                }
                let beats = entries
                    .chunks_exact(8)
                    .map(|entry| {
                        let phase = be16(entry, 0)
                            .filter(|beat| (1..=4).contains(beat))
                            .ok_or(error)?;
                        Ok::<_, &str>(GridBeat(be32(entry, 4).ok_or(error)?, phase as u8))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                grid = Some(beats);
            }
            b"PWV6" => {
                let entries = waveform_entries(tag, 20, 3, MAX_PREVIEW_POINTS).ok_or(error)?;
                let bands = entries
                    .chunks_exact(3)
                    .map(|column| [column[2], column[0], column[1]])
                    .collect();
                previews.insert(3, WaveformPreview::ThreeBand(bands));
            }
            b"PWV5" => {
                let entries = waveform_entries(tag, 24, 2, MAX_ANALYSIS_BYTES / 2).ok_or(error)?;
                let count = entries.len() / 2;
                let bins = count.min(MAX_PREVIEW_POINTS);
                let bins = (0..bins)
                    .map(|column| {
                        let start = column * count / bins;
                        let stop = (column + 1) * count / bins;
                        let value = entries[start * 2..stop * 2]
                            .chunks_exact(2)
                            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                            .max_by_key(|value| (value >> 2) & 31)
                            .unwrap_or_default();
                        [
                            (((value >> 2) & 31) * 255 / 31) as u8,
                            ((value >> 13) * 255 / 7) as u8,
                            (((value >> 10) & 7) * 255 / 7) as u8,
                            (((value >> 7) & 7) * 255 / 7) as u8,
                        ]
                    })
                    .collect();
                previews.insert(2, WaveformPreview::Rgb(bins));
            }
            kind @ (b"PWAV" | b"PWV2") => {
                let count = be32(tag, 12).ok_or(error)? as usize;
                let entries = tag.get(20..).ok_or(error)?;
                let (rank, mask) = if kind == b"PWAV" {
                    (1, 31_u16)
                } else {
                    (0, 15)
                };
                if entries.len() != count || count > MAX_PREVIEW_POINTS {
                    return Err(error.into());
                }
                if count > 0 {
                    previews.insert(
                        rank,
                        WaveformPreview::Blue(
                            entries
                                .iter()
                                .map(|byte| ((u16::from(*byte) & mask) * 255 / mask) as u8)
                                .collect(),
                        ),
                    );
                }
            }
            _ => {}
        }
        at += size;
    }
    Ok(AnalysisTags {
        audio_path: audio_path.ok_or("The analysis does not identify its audio file")?,
        waveform: previews.pop_last().map(|(_, waveform)| waveform),
        grid,
    })
}

fn waveform_entries(tag: &[u8], header: usize, width: usize, max: usize) -> Option<&[u8]> {
    let count = be32(tag, 16)? as usize;
    let entries = tag.get(header..)?;
    (be32(tag, 12)? == width as u32 && (1..=max).contains(&count) && entries.len() == count * width)
        .then_some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_cyclic_database_and_invalid_tag_bounds() {
        let mut data = vec![0_u8; 1024];
        data[4..8].copy_from_slice(&512_u32.to_le_bytes());
        data[8..12].copy_from_slice(&1_u32.to_le_bytes());
        data[36..40].copy_from_slice(&1_u32.to_le_bytes());
        data[40..44].copy_from_slice(&2_u32.to_le_bytes());
        data[516..520].copy_from_slice(&1_u32.to_le_bytes());
        data[524..528].copy_from_slice(&1_u32.to_le_bytes());
        data[539] = 0x40;
        assert!(read_track_table(&data).unwrap_err().contains("page chain"));
        let mut file = b"PMAI\0\0\0\x0c\0\0\0\x18PQTZ\0\0\0\x0c\0\0\0\0".to_vec();
        assert!(read_analysis(&file).is_err());
        file[23] = 255;
        assert!(read_analysis(&file).is_err());
        assert!(normalize_path("/PIONEER/USBANLZ/../../other.DAT").is_none());
    }

    #[test]
    #[ignore = "requires the public rekordcrate demo Device Library"]
    fn imports_public_rekordbox_export() {
        let path = std::env::var_os("OPENKONTROL_TEST_REKORDBOX_EXPORT").unwrap();
        let library = DeviceLibrary::open(Path::new(&path)).unwrap();
        let export = Uuid::new_v4();
        assert_eq!(library.len(), 2);
        assert_eq!(library.search("#2", 10)[0].record, 2);
        assert_eq!(library.search("demo track 1", 10)[0].record, 1);
        let first = &library.tracks[&1];
        let second = &library.tracks[&2];
        let mismatch =
            library.analysis(&library.root.join(&second.analysis_path), &first.audio_path);
        assert!(matches!(mismatch, Err(reason) if reason.contains("different audio file")));
        for id in 1..=2 {
            let analysis = library.import(export, id).unwrap();
            assert_eq!(analysis.track, rekordbox_track_id(export, id));
            assert!(analysis.grid.len() > 200);
            let Some(WaveformPreview::ThreeBand(ref points)) = analysis.waveform else {
                panic!("Missing real 3-band preview for record {id}");
            };
            assert_eq!(points.len(), 1200);
            assert!(points.iter().any(|bands| bands[0] != bands[1]));
        }
    }
}
