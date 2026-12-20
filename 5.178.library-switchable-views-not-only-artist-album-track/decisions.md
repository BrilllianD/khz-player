## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: library views land before multi-select (177); view model is pure src/library/views.rs (Node tree + loose tracks), LibraryView/TrackSort enums in src/config.rs
why: selection is written once over the generic row list instead of being rewritten for four views; pure model is unit-testable without egui
evidence: inferred: src/ui/library_panel.rs Row/Cache are Artist>Album specific (lines 239-300)
result: open

## 2026-12-20T11:06:27Z — Bronnikov Aleksandr

phase: -
decision: Schema v7 tracks.added_at: first insert stores unixepoch() (SQL clock, not Track.added_at); ON CONFLICT keeps an existing value and only fills a NULL from excluded.mtime when >= 0
why: Date added means when the track entered the library, which cp -p or rsync -a mtimes do not show; filling NULLs from the file mtime on rescan completes the Q2 backfill for rows that were stale at migration time
evidence: inferred: upsert_track in src/library/db.rs is the only writer of track rows (scanner apply_read, downloads upsert_one)
result: open

## 2026-12-20T11:06:27Z — Bronnikov Aleksandr

phase: -
decision: v7 backfill copies tracks.mtime into added_at inside the migration for rows with mtime <> -1; no filesystem stat under the BEGIN IMMEDIATE lock
why: User answer Q2 is file mtime; the stored mtime column is the file stamp from the last read, and stat-ing every file under the write lock could exceed the 5 s busy timeout of a concurrent opener on slow mounts
evidence: measured: migrate_v6 sets mtime = -1 for all rows, BUSY_TIMEOUT is 5 s in src/library/db.rs
result: open

## 2026-12-20T11:09:54Z — Bronnikov Aleksandr

phase: -
decision: views::build FolderTree: nodes keyed by raw path component (no case fold), deepest matching root wins, tracks outside every root under a last 'Other' node grouped by parent directory; node id segment is the raw component, not group_key
why: Folder names are case-sensitive on Linux, so group_key would merge distinct folders and break id uniqueness required by C7; deepest root keeps each track exactly once with nested roots
evidence: inferred: C7 id rule plus Track.path is absolute (src/library/mod.rs Track)
result: open

## 2026-12-20T11:09:54Z — Bronnikov Aleksandr

phase: -
decision: sort_tracks: desc reverses only the primary key; ties fall back to ascending tree order (artist, album, disc, track, path) and None (duration, added_at) sorts last in both directions; GenreArtistAlbum folds genre with group_key, untagged under '(no genre)' placed last
why: Stable, predictable order on ties; missing values at the end match the Slice 6 assumption 'None sorts last'; genre fold matches artist/album folding of today's tree
evidence: inferred: src/ui/library_panel.rs refresh sort key
result: open

## 2026-12-20T11:20:39Z — Bronnikov Aleksandr

phase: -
decision: Slice 16 row model: panel flattens views::ViewTree into a pre-order Group arena; Row = Group(arena index) | Track(library index), Line { row, depth }; open state is a HashSet of node ids shared by all views; row_tracks(row) expands children before own tracks
why: Copy+Hash rows give Slice 17 a selection model over one generic list; ids keep open state across rebuilds, views and library generations
evidence: inferred: C7 node ids are stable and unique per tree; today's Row is Artist/Album specific (src/ui/library_panel.rs Row)
result: open

## 2026-12-20T11:20:39Z — Bronnikov Aleksandr

phase: -
decision: Slice 16 header: view ComboBox sits next to LIBRARY in the header row; the 'N tracks' label moves to the status row ('N tracks', or 'n of N shown' while searching); search-forced open generalises to depth 0 at <= 200 matches, deeper at <= 60
why: Header row must fit the 260 px minimum panel width with the combo; forced-open thresholds stay today's numbers for ArtistAlbum
evidence: measured: Panel::right("library").min_size(260.0) in src/ui/mod.rs; artist_forced/album_forced in src/ui/library_panel.rs
result: open

## 2026-12-20T11:52:01Z — Bronnikov Aleksandr

phase: -
decision: First insert stores unixepoch(); a conflict fills added_at from excluded.mtime only when that stamp is >= 0
why: Copies with preserved mtimes (cp -p, rsync -a) would otherwise sort as years old though just added; stale rows (-1) must stay NULL
evidence: measured: cargo test --lib library::db first_insert_sets_added_at_to_now and v6_migrates_to_v7_backfilling_added_at pass
result: keep

## 2026-12-20T11:52:01Z — Bronnikov Aleksandr

phase: -
decision: Track.added_at is never bound by upsert_track; the database owns the value
why: A caller cannot reset the instant on a rescan, which is what keeps date-added sorting correct
evidence: measured: 5d928dc src/library/db.rs upsert_track binds 19 params; first_insert_sets_added_at_to_now asserts Some(5) is not stored
result: keep

## 2026-12-20T11:52:01Z — Bronnikov Aleksandr

phase: -
decision: v7 backfills added_at from the stored tracks.mtime for rows whose mtime <> -1
why: Stat-ing every file under the write lock could exceed the 5 s BUSY_TIMEOUT of a concurrent opener; stale rows stay NULL until the next scan re-reads them
evidence: measured: 5d928dc src/library/db.rs migrate_v7; v6_migrates_to_v7_backfilling_added_at
result: keep

## 2026-12-20T13:52:05Z — Bronnikov Aleksandr

phase: -
decision: Slice 7 fix wave proved F1 with an album-merge defect, not the brief's folder-case example
why: A case-folded FolderTree id is already caught by the fixture's A1/a1 pair; only the restored explicit Unknown Album row exposes splitting by raw album tag, so that defect alone is restored-row-specific
evidence: measured: ids_unique_per_view went 10 unique vs 13 placed and passed after revert
result: open

## 2026-12-20T13:58:43Z — Bronnikov Aleksandr

phase: -
decision: Added a 100-track case to forced_open_follows_searching_flag
why: the plan's 201-track case stays green under the planted depth-0 threshold defect (60 vs 200); 100 matches separates the two thresholds
evidence: measured: the planted defect failed the test with left 1, right 2
result: open

## 2026-12-20T13:58:43Z — Bronnikov Aleksandr

phase: -
decision: Added the FolderTree row_tracks ordering test row_tracks_puts_child_groups_before_own_tracks
why: no ported test had a group holding both child groups and its own tracks, so the planned row_tracks order defect had no red check
evidence: measured: the planted defect failed the test with left [0, 1], right [1, 0]
result: open

## 2026-12-20T14:07:24Z — Bronnikov Aleksandr

phase: -
decision: Added an exact FolderTree display-order assertion inside switching_views_keeps_search_and_every_track, beyond the plan's listed assertions.
why: The dispatch requires the committed tests to go red on Task 1 step 3's child-groups-before-own-tracks defect, and the plan's set-equality checks cannot see that order.
evidence: measured: with own tracks collected first the test panicked left [5, 0, 1, 2, 3, 7, 4, 6] right [0, 1, 2, 3, 5, 4, 7, 6]
result: open

## 2026-12-20T14:07:32Z — Bronnikov Aleksandr

phase: -
decision: Re-ran Task 1's committed forced_open_follows_searching_flag (100-track case) for Task 1 step 9's threshold defect instead of duplicating a 100-track test in Task 2.
why: Task 2's scope is view switching, open state by id and config restore; a duplicate test would add coverage without protecting anything new.
evidence: measured: forcing the depth-0 threshold to 60 made it panic left 1 right 2
result: open

## 2026-12-20T14:09:00Z — Bronnikov Aleksandr

phase: -
decision: Superseded the previous choice: added forced_open_still_uses_the_depth_zero_threshold to this commit, rather than relying only on Task 1's committed threshold test.
why: The dispatch asks that the tests committed here go red on each of Task 1's planted defects; the new test makes Task 1 step 9's defect covered by this commit's tests as well.
evidence: measured: with the depth-0 threshold set to 60 the new test panicked with left 1 right 2
result: open

