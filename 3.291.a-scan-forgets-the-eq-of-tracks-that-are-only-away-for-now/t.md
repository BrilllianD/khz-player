# A scan forgets the EQ of tracks that are only away for now

Found in the review of 271 (range b0de9ad..bed8df7), old behaviour, by reading only.

`delete_outside_roots` and `delete_unseen` (src/library/db.rs) delete the library rows and the per-track EQ choices (`eq_auto`) of every track a scan does not find. Two ways to lose the choices of music that still exists:
- an unmounted drive inside a listed music folder: the folder itself still has files, so it is pruned;
- `library_roots` was emptied by an error in the config: the next folder added is scanned (at once since 271), and everything outside it is removed.

The rows come back with the next scan, the EQ choices do not. Automatic scans (255) and play statistics (256) make this worse, so settle it before 255: EQ choices, and later the statistics, should outlive the library row.

Done when: after both cases and a scan with the music back, each track has its EQ choice again; tested with generated files.
