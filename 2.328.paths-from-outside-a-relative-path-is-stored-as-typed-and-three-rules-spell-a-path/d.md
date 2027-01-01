## 2027-01-01T20:33:42Z — claude

0.9.2, slice 3

## 2027-01-01T20:46:23Z — claude

Step 1 of 3 done in 1cc69be: every path from outside goes through paths::resolve once. Next: one rule for what is below a folder, then a check with rows stored by 0.9.1.

## 2027-01-01T21:20:12Z — claude

Every path from outside is made absolute and plain once (src/paths.rs); one rule for what is below a folder; relative library_roots and download folder count from home; no library row is lost to the spelling of its folder. Commits 1cc69be, efa1ba1, c261aa9, d1608a6 and the follow-up test commit.

