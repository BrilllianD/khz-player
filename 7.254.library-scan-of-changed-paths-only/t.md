# Library scan of changed paths only

scanner::scan takes whole roots today; let it take a set of changed paths.
- Done when: one new file is added without walking the library, and an unmounted or empty folder keeps its tracks.
