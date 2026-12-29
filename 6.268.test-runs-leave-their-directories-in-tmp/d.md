## 2026-12-29T15:55:10Z — claude

Fixed in 96ce1c4 and c17cca5: a test's directories go when its thread ends; a name used by two tests fails the run. Review approved. Directories of earlier runs (about 4,900 khz-* in /tmp) stay until a restart, /tmp is a tmpfs.

