# Tags of .oga files are not shown

Found while designing 259 (2026-12-30, lofty 0.25.4, generated files): `tags::read` shows no tags for a `.oga` file with Vorbis in it, although they are there, and for Opus named `.ogg`; lofty cannot read FLAC in Ogg at all. Where: the choice of the file type in src/library/tags.rs. Until it is fixed the tag editor of 0.9.0 refuses `.oga` (plan: ~/.claude/plans/khz-0.9.0/slice-3.md). Done when the tags of a Vorbis `.oga` are shown, and the rule in `tag_write` is reviewed.
