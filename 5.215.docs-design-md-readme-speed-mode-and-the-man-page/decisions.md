## 2026-12-23T03:51:55Z — Bronnikov Aleksandr

phase: -
decision: Doc-key test spells each binding from (Modifiers, Key) with a test-owned per-key table (README arrows, man words), panics on an unmapped Key, and matches whole tokens: README backtick spans in the Keyboard section, man bold .B/.BR args in .SH KEYS
why: Substring search would pass on '-' or '[' anywhere in the file, and spelling Shift+PgUp only as 'with Shift' cannot be checked; whole tokens scoped to the section make a missing key fail
evidence: inferred: README.md has '[' in the Omarchy section (line 354) and '-' everywhere; README/man say 'with Shift' for Shift+PgUp/PgDn/Home/End
result: open

