use std::collections::HashMap;
use std::sync::Arc;

use aniwatch_types::{AiringTable, MalId, MediaCardTable, MediaId, RelatedMedia};
use rusqlite::{params, OptionalExtension};
use smol_str::SmolStr;

use crate::error::StoreError;

use super::{prepare_id_query, SqliteStore, ID_BATCH_SIZE};

pub(super) struct NormalizedRuTitle {
    pub(super) media_id: MediaId,
    pub(super) norm_title: Box<str>,
}

/// Summary counts and build timestamp for the locally indexed `animori-data` tables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DatasetStats {
    pub titles_count: u32,
    pub pairs_count: u32,
    pub built_at: Option<String>,
}

/// Ranked AniList `MediaId` matches returned by local Russian dataset search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RussianTitleMatches {
    pub media_ids: Vec<MediaId>,
    pub exact_ids: Vec<MediaId>,
    pub total_matches: usize,
    pub dataset_non_empty: bool,
}

fn normalize_search_text_into(input: &str, out: &mut String) {
    out.clear();
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(if lc == 'ё' { 'е' } else { lc });
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
}

fn contains_phrase_at_word_boundary(haystack: &str, needle: &str) -> bool {
    if haystack.starts_with(needle) {
        return true;
    }
    for (idx, b) in haystack.bytes().enumerate() {
        if b == b' ' && haystack[idx + 1..].starts_with(needle) {
            return true;
        }
    }
    false
}

impl SqliteStore {
    /// Looks up a MAL ID for an AniList `MediaId` from the indexed `dataset_mal_map`.
    pub fn lookup_mal_id(&self, anilist_id: MediaId) -> Result<Option<MalId>, StoreError> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT mal_id FROM dataset_mal_map WHERE anilist_id = ?1")?;
        let raw: Option<i64> = stmt
            .query_row(params![i64::from(anilist_id.get())], |r| r.get(0))
            .optional()?;
        raw.map(MalId::try_from).transpose().map_err(Into::into)
    }

    /// Looks up the AniList `MediaId` corresponding to a MAL ID using the `dataset_mal_map` reverse index.
    pub fn lookup_anilist_by_mal(&self, mal_id: MalId) -> Result<Option<MediaId>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT anilist_id FROM dataset_mal_map WHERE mal_id = ?1 LIMIT 1",
        )?;
        let raw: Option<i64> = stmt
            .query_row(params![i64::from(mal_id.get())], |r| r.get(0))
            .optional()?;
        Ok(raw.and_then(|v| MediaId::try_from(v).ok()))
    }

    /// Looks up a Russian title by `MalId` from `dataset_titles`.
    pub fn lookup_russian_title(&self, mal_id: MalId) -> Result<Option<SmolStr>, StoreError> {
        let conn = self.read_conn();
        let mut stmt =
            conn.prepare_cached("SELECT ru_title FROM dataset_titles WHERE mal_id = ?1")?;
        let raw: Option<String> = stmt
            .query_row(params![i64::from(mal_id.get())], |r| r.get(0))
            .optional()?;
        Ok(raw.filter(|s| !s.is_empty()).map(SmolStr::from))
    }

    /// Looks up a Russian title directly by AniList `MediaId` via `dataset_mal_map` + `dataset_titles`.
    pub fn lookup_russian_title_by_anilist(
        &self,
        anilist_id: MediaId,
    ) -> Result<Option<SmolStr>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT dt.ru_title
             FROM dataset_mal_map dm
             JOIN dataset_titles dt ON dt.mal_id = dm.mal_id
             WHERE dm.anilist_id = ?1",
        )?;
        let raw: Option<String> = stmt
            .query_row(params![i64::from(anilist_id.get())], |r| r.get(0))
            .optional()?;
        Ok(raw.filter(|s| !s.is_empty()).map(SmolStr::from))
    }

    /// Atomically replaces the indexed `animori-data` dataset tables in a single transaction.
    pub fn bulk_replace_dataset(
        &self,
        titles: &[(u32, &str)],
        mal_map: &[(u32, u32)],
        built_at: &str,
        etag: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM dataset_titles", [])?;
        tx.execute("DELETE FROM dataset_mal_map", [])?;
        {
            let mut stmt_titles = tx.prepare_cached(
                "INSERT OR REPLACE INTO dataset_titles (mal_id, ru_title) VALUES (?1, ?2)",
            )?;
            for &(mal_id, ru_title) in titles {
                if mal_id > 0 && !ru_title.is_empty() {
                    stmt_titles.execute(params![i64::from(mal_id), ru_title])?;
                }
            }

            let mut stmt_map = tx.prepare_cached(
                "INSERT INTO dataset_mal_map (anilist_id, mal_id) VALUES (?1, ?2)
                 ON CONFLICT(anilist_id) DO UPDATE SET mal_id = MIN(dataset_mal_map.mal_id, excluded.mal_id)",
            )?;
            for &(mal_id, anilist_id) in mal_map {
                if mal_id > 0 && anilist_id > 0 {
                    stmt_map.execute(params![i64::from(anilist_id), i64::from(mal_id)])?;
                }
            }

            let mut stmt_meta = tx.prepare_cached(
                "INSERT INTO dataset_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?;
            stmt_meta.execute(params!["built_at", built_at])?;
            if let Some(tag) = etag {
                stmt_meta.execute(params!["etag", tag])?;
            }
        }
        tx.commit()?;
        *self.ru_search_index.write() = None;
        Ok(())
    }

    /// Reads a metadata value from `dataset_meta`.
    pub fn get_dataset_meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached("SELECT value FROM dataset_meta WHERE key = ?1")?;
        stmt.query_row(params![key], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    /// Returns row counts and `built_at` metadata for the locally indexed `animori-data` tables.
    pub fn dataset_stats(&self) -> Result<DatasetStats, StoreError> {
        let conn = self.read_conn();
        let titles_raw: i64 =
            conn.query_row("SELECT COUNT(*) FROM dataset_titles", [], |r| r.get(0))?;
        let pairs_raw: i64 =
            conn.query_row("SELECT COUNT(*) FROM dataset_mal_map", [], |r| r.get(0))?;
        let built_at: Option<String> = conn
            .prepare_cached("SELECT value FROM dataset_meta WHERE key = 'built_at'")?
            .query_row([], |r| r.get(0))
            .optional()?;
        Ok(DatasetStats {
            titles_count: u32::try_from(titles_raw).unwrap_or(u32::MAX),
            pairs_count: u32::try_from(pairs_raw).unwrap_or(u32::MAX),
            built_at: built_at.filter(|s| !s.is_empty()),
        })
    }

    /// Batch-resolves MAL IDs to AniList `MediaId`s using chunked `IN (...)` queries.
    pub fn lookup_anilist_ids_by_mal(
        &self,
        mal_ids: &[MalId],
    ) -> Result<HashMap<MalId, MediaId>, StoreError> {
        let mut out = HashMap::with_capacity(mal_ids.len());
        if mal_ids.is_empty() {
            return Ok(out);
        }
        let conn = self.read_conn();
        for chunk in mal_ids.chunks(ID_BATCH_SIZE) {
            let mut stmt = prepare_id_query(
                &conn,
                "SELECT mal_id, anilist_id FROM dataset_mal_map WHERE mal_id",
                chunk.len(),
            )?;
            let ids = chunk.iter().map(|m| m.get());
            let mut rows = stmt.query(rusqlite::params_from_iter(ids))?;
            while let Some(row) = rows.next()? {
                let mal_raw: i64 = row.get(0)?;
                let ani_raw: i64 = row.get(1)?;
                if let (Ok(mal), Ok(ani)) = (MalId::try_from(mal_raw), MediaId::try_from(ani_raw)) {
                    out.entry(mal).or_insert(ani);
                }
            }
        }
        Ok(out)
    }

    /// Populates `russian_titles` (and missing `mal_ids`) on a `MediaCardTable` from SQLite
    /// using chunked batch queries instead of per-row N+1 round-trips.
    pub fn enrich_cards_with_russian_titles(
        &self,
        table: &mut MediaCardTable,
    ) -> Result<(), StoreError> {
        if table.is_empty() {
            return Ok(());
        }

        let mut missing_anilist: Vec<i64> = Vec::new();
        for i in 0..table.len() {
            if table.mal_ids[i].is_none() {
                missing_anilist.push(i64::from(table.ids[i].get()));
            }
        }

        let conn = self.read_conn();
        if !missing_anilist.is_empty() {
            let mut resolved_mal: HashMap<u32, MalId> = HashMap::with_capacity(missing_anilist.len());
            for chunk in missing_anilist.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT anilist_id, mal_id FROM dataset_mal_map WHERE anilist_id",
                    chunk.len(),
                )?;
                let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().copied()))?;
                while let Some(row) = rows.next()? {
                    let ani_raw: i64 = row.get(0)?;
                    let mal_raw: i64 = row.get(1)?;
                    if let (Ok(ani), Ok(mal)) = (u32::try_from(ani_raw), MalId::try_from(mal_raw)) {
                        resolved_mal.insert(ani, mal);
                    }
                }
            }
            for i in 0..table.len() {
                if table.mal_ids[i].is_none() {
                    if let Some(&mal) = resolved_mal.get(&table.ids[i].get()) {
                        table.mal_ids[i] = Some(mal);
                    }
                }
            }
        }

        let mut needed_mal: Vec<i64> = Vec::new();
        for i in 0..table.len() {
            if table.russian_titles[i].is_none() {
                if let Some(m) = table.mal_ids[i] {
                    needed_mal.push(i64::from(m.get()));
                }
            }
        }
        if !needed_mal.is_empty() {
            let mut ru_by_mal: HashMap<u32, SmolStr> = HashMap::with_capacity(needed_mal.len());
            for chunk in needed_mal.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT mal_id, ru_title FROM dataset_titles WHERE mal_id",
                    chunk.len(),
                )?;
                let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().copied()))?;
                while let Some(row) = rows.next()? {
                    let mal_raw: i64 = row.get(0)?;
                    let ru: String = row.get(1)?;
                    if !ru.is_empty() {
                        if let Ok(mal) = u32::try_from(mal_raw) {
                            ru_by_mal.insert(mal, SmolStr::from(ru));
                        }
                    }
                }
            }
            for i in 0..table.len() {
                if table.russian_titles[i].is_none() {
                    if let Some(m) = table.mal_ids[i] {
                        if let Some(ru) = ru_by_mal.get(&m.get()) {
                            table.russian_titles[i] = Some(ru.clone());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Populates `russian_titles` (and missing `mal_ids`) on a slice of `RelatedMedia`
    /// using chunked batch queries.
    pub fn enrich_related_with_russian_titles(
        &self,
        related: &mut [RelatedMedia],
    ) -> Result<(), StoreError> {
        if related.is_empty() {
            return Ok(());
        }

        let mut missing_anilist: Vec<i64> = Vec::new();
        for item in related.iter() {
            if item.mal_id.is_none() {
                missing_anilist.push(i64::from(item.id.get()));
            }
        }

        let conn = self.read_conn();
        if !missing_anilist.is_empty() {
            let mut resolved_mal: HashMap<u32, MalId> =
                HashMap::with_capacity(missing_anilist.len());
            for chunk in missing_anilist.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT anilist_id, mal_id FROM dataset_mal_map WHERE anilist_id",
                    chunk.len(),
                )?;
                let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().copied()))?;
                while let Some(row) = rows.next()? {
                    let ani_raw: i64 = row.get(0)?;
                    let mal_raw: i64 = row.get(1)?;
                    if let (Ok(ani), Ok(mal)) = (u32::try_from(ani_raw), MalId::try_from(mal_raw)) {
                        resolved_mal.insert(ani, mal);
                    }
                }
            }
            for item in related.iter_mut() {
                if item.mal_id.is_none() {
                    if let Some(&mal) = resolved_mal.get(&item.id.get()) {
                        item.mal_id = Some(mal);
                    }
                }
            }
        }

        let mut needed_mal: Vec<i64> = Vec::new();
        for item in related.iter() {
            if item.russian_title.is_none() {
                if let Some(m) = item.mal_id {
                    needed_mal.push(i64::from(m.get()));
                }
            }
        }
        if !needed_mal.is_empty() {
            let mut ru_by_mal: HashMap<u32, SmolStr> = HashMap::with_capacity(needed_mal.len());
            for chunk in needed_mal.chunks(ID_BATCH_SIZE) {
                let mut stmt = prepare_id_query(
                    &conn,
                    "SELECT mal_id, ru_title FROM dataset_titles WHERE mal_id",
                    chunk.len(),
                )?;
                let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().copied()))?;
                while let Some(row) = rows.next()? {
                    let mal_raw: i64 = row.get(0)?;
                    let ru: String = row.get(1)?;
                    if !ru.is_empty() {
                        if let Ok(mal) = u32::try_from(mal_raw) {
                            ru_by_mal.insert(mal, SmolStr::from(ru));
                        }
                    }
                }
            }
            for item in related.iter_mut() {
                if item.russian_title.is_none() {
                    if let Some(m) = item.mal_id {
                        if let Some(ru) = ru_by_mal.get(&m.get()) {
                            item.russian_title = Some(ru.clone());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Populates `russian_titles` on an `AiringTable` from `dataset_mal_map` + `dataset_titles`
    /// using chunked batch queries.
    pub fn enrich_airing_with_russian_titles(
        &self,
        table: &mut AiringTable,
    ) -> Result<(), StoreError> {
        if table.is_empty() {
            return Ok(());
        }
        let mut needed_ids: Vec<i64> = Vec::new();
        for i in 0..table.len() {
            if table.russian_titles[i].is_none() {
                needed_ids.push(i64::from(table.media_ids[i].get()));
            }
        }
        if needed_ids.is_empty() {
            return Ok(());
        }

        let conn = self.read_conn();
        let mut ru_by_ani: HashMap<u32, SmolStr> = HashMap::with_capacity(needed_ids.len());
        for chunk in needed_ids.chunks(ID_BATCH_SIZE) {
            let mut stmt = prepare_id_query(
                &conn,
                "SELECT dm.anilist_id, dt.ru_title
                 FROM dataset_mal_map dm
                 JOIN dataset_titles dt ON dt.mal_id = dm.mal_id
                 WHERE dm.anilist_id",
                chunk.len(),
            )?;
            let mut rows = stmt.query(rusqlite::params_from_iter(chunk.iter().copied()))?;
            while let Some(row) = rows.next()? {
                let ani_raw: i64 = row.get(0)?;
                let ru: String = row.get(1)?;
                if !ru.is_empty() {
                    if let Ok(ani) = u32::try_from(ani_raw) {
                        ru_by_ani.insert(ani, SmolStr::from(ru));
                    }
                }
            }
        }
        for i in 0..table.len() {
            if table.russian_titles[i].is_none() {
                if let Some(ru) = ru_by_ani.get(&table.media_ids[i].get()) {
                    table.russian_titles[i] = Some(ru.clone());
                }
            }
        }
        Ok(())
    }

    fn load_or_build_ru_search_index(&self) -> Result<Arc<[NormalizedRuTitle]>, StoreError> {
        if let Some(cached) = self.ru_search_index.read().as_ref() {
            return Ok(Arc::clone(cached));
        }

        let built: Arc<[NormalizedRuTitle]> = {
            let conn = self.read_conn();
            let mut stmt = conn.prepare_cached(
                "SELECT dm.anilist_id, dt.ru_title
                 FROM dataset_titles dt
                 JOIN dataset_mal_map dm ON dm.mal_id = dt.mal_id",
            )?;
            let mut rows = stmt.query([])?;
            let mut norm_title = String::with_capacity(128);
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                let ani_raw: i64 = row.get(0)?;
                let ru_title = row.get_ref(1)?.as_str().map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                let Ok(media_id) = MediaId::try_from(ani_raw) else {
                    continue;
                };
                normalize_search_text_into(ru_title, &mut norm_title);
                if norm_title.is_empty() {
                    continue;
                }
                entries.push(NormalizedRuTitle {
                    media_id,
                    norm_title: norm_title.clone().into_boxed_str(),
                });
            }
            entries.into()
        };

        let mut guard = self.ru_search_index.write();
        *guard = Some(Arc::clone(&built));
        Ok(built)
    }

    /// Searches locally indexed Russian titles (Unicode case-insensitive, `ё`→`е`,
    /// punctuation-stripped) using a cached in-memory normalized index and returns ranked AniList `MediaId` matches.
    pub fn search_russian_titles(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<RussianTitleMatches, StoreError> {
        let mut norm_query = String::with_capacity(query.len());
        normalize_search_text_into(query, &mut norm_query);
        let tokens: Vec<&str> = norm_query.split(' ').filter(|s| !s.is_empty()).collect();

        let index = self.load_or_build_ru_search_index()?;
        let dataset_non_empty = !index.is_empty();
        if tokens.is_empty() || max_results == 0 {
            return Ok(RussianTitleMatches {
                media_ids: Vec::new(),
                exact_ids: Vec::new(),
                total_matches: 0,
                dataset_non_empty,
            });
        }

        let mut matched: Vec<(u8, u16, MediaId)> = Vec::new();
        for entry in index.iter() {
            let norm_title = entry.norm_title.as_ref();
            let rank = if norm_title == norm_query {
                Some(0u8)
            } else if norm_title.starts_with(&norm_query) {
                Some(1u8)
            } else if contains_phrase_at_word_boundary(norm_title, &norm_query) {
                Some(2u8)
            } else if tokens
                .iter()
                .all(|tok| norm_title.split(' ').any(|w| w.starts_with(tok)))
            {
                Some(3u8)
            } else if tokens.iter().all(|tok| norm_title.contains(tok)) {
                Some(4u8)
            } else {
                None
            };
            if let Some(rank) = rank {
                let len_key = u16::try_from(norm_title.len()).unwrap_or(u16::MAX);
                matched.push((rank, len_key, entry.media_id));
            }
        }

        let total_matches = matched.len();
        matched.sort_unstable_by_key(|&(rank, len, id)| (rank, len, id.get()));
        let exact_ids = matched
            .iter()
            .filter(|&&(rank, _, _)| rank == 0)
            .take(max_results)
            .map(|&(_, _, id)| id)
            .collect();
        let media_ids = matched
            .into_iter()
            .take(max_results)
            .map(|(_, _, id)| id)
            .collect();

        Ok(RussianTitleMatches {
            media_ids,
            exact_ids,
            total_matches,
            dataset_non_empty,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ru_search_index_caches_and_invalidates_on_bulk_replace() {
        let store = SqliteStore::open_in_memory().unwrap();
        store
            .bulk_replace_dataset(
                &[(100, "Провожающая в последний путь Фрирен")],
                &[(100, 154587)],
                "2026-01-01",
                None,
            )
            .unwrap();

        let hit1 = store.search_russian_titles("фрирен", 10).unwrap();
        assert_eq!(hit1.media_ids, vec![MediaId::try_from(154587u32).unwrap()]);
        assert!(store.ru_search_index.read().is_some());

        store
            .bulk_replace_dataset(
                &[(200, "Евангелион нового поколения")],
                &[(200, 30)],
                "2026-01-02",
                None,
            )
            .unwrap();
        assert!(store.ru_search_index.read().is_none());

        let old = store.search_russian_titles("фрирен", 10).unwrap();
        assert!(old.media_ids.is_empty());
        assert!(old.dataset_non_empty);

        let hit2 = store.search_russian_titles("евангелион", 10).unwrap();
        assert_eq!(hit2.media_ids, vec![MediaId::try_from(30u32).unwrap()]);
    }
}
