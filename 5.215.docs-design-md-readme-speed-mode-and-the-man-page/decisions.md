## 2026-12-23T03:51:55Z — Bronnikov Aleksandr

phase: -
decision: Doc-key test spells each binding from (Modifiers, Key) with a test-owned per-key table (README arrows, man words), panics on an unmapped Key, and matches whole tokens: README backtick spans in the Keyboard section, man bold .B/.BR args in .SH KEYS
why: Substring search would pass on '-' or '[' anywhere in the file, and spelling Shift+PgUp only as 'with Shift' cannot be checked; whole tokens scoped to the section make a missing key fail
evidence: inferred: README.md has '[' in the Omarchy section (line 354) and '-' everywhere; README/man say 'with Shift' for Shift+PgUp/PgDn/Home/End
result: open

## 2026-12-23T03:51:57Z — Bronnikov Aleksandr

phase: -
decision: README and man list Shift+PgUp, Shift+PgDn, Shift+Home, Shift+End explicitly, and README adds = to the volume row
why: Every PLAYLIST_BINDINGS/BINDINGS row must appear as its own token for the test to enforce it
evidence: measured: README.md:136-166 lacks a literal = and Shift+PgUp tokens; khz-player.1:97-125 says 'With Shift'
result: open

